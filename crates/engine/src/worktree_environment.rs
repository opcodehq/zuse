//! What a worktree gets besides its files: ports of its own, variables naming
//! them, and copies of local files Git does not carry.
//!
//! One file in the device root holds every reservation, because all profiles on
//! a computer share its ports. Each change locks that file, reads it, and
//! replaces it, so nothing here depends on one engine's memory.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, TcpListener};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zuse_protocol::{
    EnvironmentVariable, ProjectEnvironment, WorktreeEnvironment, WorktreeFileCopy,
    WorktreeTeardown,
};
use zuse_providers::checkout_env;

use crate::EngineError;

pub const DEFAULT_PORT_COUNT: u16 = 10;
pub const MAX_PORT_COUNT: u16 = 50;
pub const MAX_COPY_FILES: usize = 50;
const MAX_COPY_FILE_BYTES: u64 = 5 * 1024 * 1024;
const MAX_COPY_TOTAL_BYTES: u64 = 20 * 1024 * 1024;

const STORE_FILE: &str = "worktree-environments.json";
const LOCK_FILE: &str = "worktree-environments.lock";
/// Below every system's range for outgoing connections, so an unrelated
/// connection does not land on a reserved port.
const FIRST_PORT: u16 = 20_000;
const LAST_PORT: u16 = 29_999;
/// Blocks start on a round number, which is easier to recognise.
const PORT_STEP: u16 = 10;
/// Removed worktrees remembered for their last teardown and ports.
const MAX_REMOVED: usize = 200;

pub fn default_environment() -> ProjectEnvironment {
    ProjectEnvironment {
        port_count: DEFAULT_PORT_COUNT,
        copy_files: Vec::new(),
    }
}

/// Check a project's settings and tidy its list of files.
pub fn validate(environment: ProjectEnvironment) -> Result<ProjectEnvironment, EngineError> {
    if environment.port_count > MAX_PORT_COUNT {
        return Err(EngineError::Other(format!(
            "A worktree can reserve at most {MAX_PORT_COUNT} ports"
        )));
    }
    let mut copy_files: Vec<String> = Vec::new();
    for path in environment.copy_files {
        let path = path.trim();
        let path = path.strip_prefix("./").unwrap_or(path).to_string();
        if path.is_empty() || copy_files.contains(&path) {
            continue;
        }
        if path.chars().any(char::is_control) || path.len() > 1024 || relative(&path).is_none() {
            return Err(EngineError::Other(format!(
                "File to copy must be a path inside the project: {}",
                path.escape_debug()
            )));
        }
        copy_files.push(path);
    }
    if copy_files.len() > MAX_COPY_FILES {
        return Err(EngineError::Other(format!(
            "A project can copy at most {MAX_COPY_FILES} files into a worktree"
        )));
    }
    Ok(ProjectEnvironment {
        port_count: environment.port_count,
        copy_files,
    })
}

/// A path that stays below the folder it is joined to and out of `.git`.
fn relative(path: &str) -> Option<&Path> {
    let path = Path::new(path);
    let inside = path.components().next().is_some()
        && path.components().all(|part| {
            matches!(part, Component::Normal(name) if !name.eq_ignore_ascii_case(".git"))
        });
    inside.then_some(path)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    /// Canonical, for comparing; `path` is how the worktree was created.
    checkout: PathBuf,
    path: PathBuf,
    project: PathBuf,
    name: String,
    /// Kept after removal so a restored worktree can have the same ports.
    #[serde(default)]
    first_port: Option<u16>,
    port_count: u16,
    #[serde(default)]
    files: Vec<WorktreeFileCopy>,
    #[serde(default)]
    removed: bool,
    #[serde(default)]
    teardown: Option<WorktreeTeardown>,
}

impl Record {
    fn ports(&self) -> Vec<u16> {
        match self.first_port {
            Some(first) if !self.removed => (first..first + self.port_count).collect(),
            _ => Vec::new(),
        }
    }

    fn holds(&self, first: u16, count: u16) -> bool {
        !self.removed
            && self
                .first_port
                .is_some_and(|own| first < own + self.port_count && own < first + count)
    }

    fn variables(&self) -> Vec<EnvironmentVariable> {
        let mut variables = vec![
            (
                "ZUSE_PROJECT_ROOT".to_string(),
                display_path(&self.project),
            ),
            (
                "ZUSE_WORKTREE_PATH".to_string(),
                self.path.to_string_lossy().into_owned(),
            ),
            ("ZUSE_WORKTREE_NAME".to_string(), self.name.clone()),
        ];
        let ports = self.ports();
        if !ports.is_empty() {
            variables.push(("ZUSE_PORT_COUNT".to_string(), ports.len().to_string()));
        }
        for (index, port) in ports.iter().enumerate() {
            let name = match index {
                0 => "ZUSE_PORT".to_string(),
                index => format!("ZUSE_PORT_{index}"),
            };
            variables.push((name, port.to_string()));
        }
        variables
            .into_iter()
            .map(|(name, value)| EnvironmentVariable { name, value })
            .collect()
    }

    fn publish(&self) {
        checkout_env::publish(
            &self.checkout,
            self.variables()
                .into_iter()
                .map(|variable| (variable.name, variable.value))
                .collect(),
        );
    }

    fn describe(&self) -> WorktreeEnvironment {
        WorktreeEnvironment {
            name: self.name.clone(),
            path: self.path.to_string_lossy().into_owned(),
            ports: self.ports(),
            variables: if self.removed {
                Vec::new()
            } else {
                self.variables()
            },
            files: self.files.clone(),
            teardown: self.teardown.clone(),
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Records {
    #[serde(default)]
    worktrees: Vec<Record>,
}

impl Records {
    fn find(&self, path: &Path) -> Option<usize> {
        let resolved = canonical(path);
        self.worktrees
            .iter()
            .position(|record| record.checkout == resolved || record.path == path)
    }
}

/// The path as a command expects it, without the verbatim prefix Windows adds.
fn display_path(path: &Path) -> String {
    let path = path.to_string_lossy();
    #[cfg(windows)]
    if let Some(simple) = path.strip_prefix(r"\\?\")
        && !simple.starts_with("UNC")
    {
        return simple.to_string();
    }
    path.into_owned()
}

fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// The environments of this computer's worktrees.
#[derive(Clone)]
pub struct WorktreeEnvironments {
    root: PathBuf,
}

impl WorktreeEnvironments {
    /// Read what earlier runs reserved and publish it to new processes.
    pub fn open(root: &Path) -> Self {
        let environments = Self {
            root: root.to_path_buf(),
        };
        match environments.read() {
            Ok(records) => {
                for record in records.worktrees.iter().filter(|record| !record.removed) {
                    record.publish();
                }
            }
            Err(error) => tracing::warn!(%error, "worktree environments could not be read"),
        }
        environments
    }

    fn read(&self) -> Result<Records, EngineError> {
        match std::fs::read(self.root.join(STORE_FILE)) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| {
                EngineError::Other(format!("Saved worktree environments are damaged: {error}"))
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Records::default()),
            Err(error) => Err(error.into()),
        }
    }

    fn change<T>(
        &self,
        change: impl FnOnce(&mut Records) -> Result<T, EngineError>,
    ) -> Result<T, EngineError> {
        std::fs::create_dir_all(&self.root)?;
        // Closing the file at the end of this call releases the lock.
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.root.join(LOCK_FILE))?;
        lock.lock()?;
        let mut records = self.read()?;
        let result = change(&mut records)?;
        let mut file = tempfile::NamedTempFile::new_in(&self.root)?;
        serde_json::to_writer_pretty(&mut file, &records)
            .map_err(|error| EngineError::Other(error.to_string()))?;
        file.write_all(b"\n")?;
        file.as_file().sync_all()?;
        file.persist(self.root.join(STORE_FILE))
            .map_err(|error| EngineError::Io(error.error))?;
        lock.unlock()?;
        Ok(result)
    }

    /// Reserve ports for a worktree that has none. One that already holds its
    /// ports keeps them, whatever the project's settings say now.
    fn reserve(
        &self,
        project: &Path,
        worktree: &Path,
        port_count: u16,
        files: Option<Vec<WorktreeFileCopy>>,
    ) -> Result<WorktreeEnvironment, EngineError> {
        let checkout = canonical(worktree);
        let record = self.change(|records| {
            let previous = records
                .find(worktree)
                .map(|index| records.worktrees.remove(index));
            if let Some(mut held) = previous.clone().filter(|record| !record.removed) {
                if let Some(files) = files {
                    held.files = files;
                }
                records.worktrees.push(held.clone());
                return Ok(held);
            }
            // A worktree removed outside Zuse no longer needs its ports. One
            // whose whole location is missing may only be on a detached disk.
            records.worktrees.retain(|record| {
                record.removed
                    || record.checkout.exists()
                    || !record.checkout.parent().is_some_and(Path::exists)
            });
            let preferred = previous.as_ref().and_then(|record| record.first_port);
            let first_port = match port_count {
                0 => None,
                count => Some(
                    free_block(&records.worktrees, &checkout, preferred, count).ok_or_else(
                        || EngineError::Other("No free ports are left for this worktree".into()),
                    )?,
                ),
            };
            let record = Record {
                name: checkout
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                checkout: checkout.clone(),
                path: worktree.to_path_buf(),
                project: canonical(project),
                first_port,
                port_count,
                files: files
                    .or_else(|| previous.map(|record| record.files))
                    .unwrap_or_default(),
                removed: false,
                teardown: None,
            };
            records.worktrees.push(record.clone());
            Ok(record)
        })?;
        record.publish();
        Ok(record.describe())
    }

    /// Set up a worktree whose files were just checked out.
    pub fn prepare(
        &self,
        project: &Path,
        worktree: &Path,
        settings: &ProjectEnvironment,
    ) -> Result<WorktreeEnvironment, EngineError> {
        let files = copy_files(project, worktree, &settings.copy_files);
        self.reserve(project, worktree, settings.port_count, Some(files))
    }

    /// Give a worktree that already has its files ports, if it has none.
    pub fn ensure(
        &self,
        project: &Path,
        worktree: &Path,
        settings: &ProjectEnvironment,
    ) -> Result<WorktreeEnvironment, EngineError> {
        let records = self.read()?;
        if let Some(index) = records.find(worktree)
            && !records.worktrees[index].removed
        {
            records.worktrees[index].publish();
            return Ok(records.worktrees[index].describe());
        }
        self.reserve(project, worktree, settings.port_count, None)
    }

    pub fn get(&self, worktree: &Path) -> Result<Option<WorktreeEnvironment>, EngineError> {
        let records = self.read()?;
        Ok(records
            .find(worktree)
            .map(|index| records.worktrees[index].describe()))
    }

    /// The worktree's files are gone: its ports are free again. Its teardown
    /// stays readable from the archived chat.
    pub fn release(
        &self,
        worktree: &Path,
        teardown: Option<WorktreeTeardown>,
    ) -> Result<(), EngineError> {
        self.withdraw(worktree, |records, index| {
            let mut record = records.worktrees.remove(index);
            record.removed = true;
            record.teardown = teardown.or(record.teardown);
            records.worktrees.push(record);
            let removed = records.worktrees.iter().filter(|r| r.removed).count();
            let mut extra = removed.saturating_sub(MAX_REMOVED);
            records.worktrees.retain(|record| {
                let drop = record.removed && extra > 0;
                extra -= usize::from(drop);
                !drop
            });
        })
    }

    /// The worktree and its chat are gone.
    pub fn forget(&self, worktree: &Path) -> Result<(), EngineError> {
        self.withdraw(worktree, |records, index| {
            records.worktrees.remove(index);
        })
    }

    fn withdraw(
        &self,
        worktree: &Path,
        change: impl FnOnce(&mut Records, usize),
    ) -> Result<(), EngineError> {
        if self.read()?.find(worktree).is_none() {
            return Ok(());
        }
        let checkout = self.change(|records| {
            Ok(records.find(worktree).map(|index| {
                let checkout = records.worktrees[index].checkout.clone();
                change(records, index);
                checkout
            }))
        })?;
        if let Some(checkout) = checkout {
            checkout_env::withdraw(&checkout);
        }
        Ok(())
    }
}

/// The first block nobody holds and nothing listens on. The search starts at a
/// place the worktree's path decides, so separate installations on one computer
/// rarely pick the same block.
fn free_block(
    records: &[Record],
    checkout: &Path,
    preferred: Option<u16>,
    count: u16,
) -> Option<u16> {
    let blocks = (LAST_PORT - FIRST_PORT + 1) / PORT_STEP;
    let digest = Sha256::digest(checkout.as_os_str().as_encoded_bytes());
    let start = u16::from_be_bytes([digest[0], digest[1]]) % blocks;
    preferred
        .into_iter()
        .chain((0..blocks).map(|offset| FIRST_PORT + (start + offset) % blocks * PORT_STEP))
        .filter(|first| *first >= FIRST_PORT && *first + (count - 1) <= LAST_PORT)
        .find(|first| {
            !records.iter().any(|record| record.holds(*first, count))
                && (*first..*first + count).all(port_is_free)
        })
}

fn port_is_free(port: u16) -> bool {
    // A listener on one address does not always stop a bind to the other.
    let free = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok()
        && TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).is_ok();
    // A computer without IPv6 reports other errors, which say nothing.
    free && !TcpListener::bind((Ipv6Addr::LOCALHOST, port))
        .is_err_and(|error| error.kind() == std::io::ErrorKind::AddrInUse)
}

fn copy_files(project: &Path, worktree: &Path, paths: &[String]) -> Vec<WorktreeFileCopy> {
    let mut remaining = MAX_COPY_TOTAL_BYTES;
    paths
        .iter()
        .take(MAX_COPY_FILES)
        .map(|path| WorktreeFileCopy {
            path: path.clone(),
            skipped: match copy_file(project, worktree, path, &mut remaining) {
                Ok(()) => None,
                Err(reason) => Some(reason),
            },
        })
        .collect()
}

/// Copy one file, or say why not. Never replaces a file, never leaves either
/// folder through a link, and only copies what Git ignores in the worktree, so
/// a copy can not be staged by accident.
fn copy_file(
    project: &Path,
    worktree: &Path,
    path: &str,
    remaining: &mut u64,
) -> Result<(), String> {
    let unreadable = |error: std::io::Error| format!("could not be copied ({error})");
    let relative = relative(path).ok_or("not a path inside the project")?;
    let project = std::fs::canonicalize(project).map_err(unreadable)?;
    let worktree = std::fs::canonicalize(worktree).map_err(unreadable)?;

    let source = match std::fs::canonicalize(project.join(relative)) {
        Ok(source) => source,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err("not found in the project".into());
        }
        Err(error) => return Err(unreadable(error)),
    };
    let inside = source.strip_prefix(&project).is_ok_and(|path| {
        !path.components().any(|part| {
            matches!(part, Component::Normal(name) if name.eq_ignore_ascii_case(".git"))
        })
    });
    if !inside {
        return Err("links to a place outside the project".into());
    }
    if !source.metadata().map_err(unreadable)?.is_file() {
        return Err("not a file".into());
    }

    let target = worktree.join(relative);
    let mut folder = worktree.clone();
    for part in relative.parent().into_iter().flat_map(Path::components) {
        folder.push(part);
        match std::fs::symlink_metadata(&folder) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => return Err("its folder is not a plain folder in the worktree".into()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            Err(error) => return Err(unreadable(error)),
        }
    }
    if std::fs::symlink_metadata(&target).is_ok() {
        return Err("already in the worktree".into());
    }
    let ignored = std::process::Command::new("git")
        .current_dir(&worktree)
        .args(["check-ignore", "--quiet", "--"])
        .arg(relative)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(unreadable)?;
    if !ignored.success() {
        return Err("not ignored by Git; add it to .gitignore first".into());
    }

    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // The path was resolved above: a link here now was put there since.
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(&source).map_err(unreadable)?;
    let metadata = file.metadata().map_err(unreadable)?;
    if !metadata.is_file() {
        return Err("not a file".into());
    }
    let limit = MAX_COPY_FILE_BYTES.min(*remaining);
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(unreadable)?;
    let size = bytes.len() as u64;
    if size > MAX_COPY_FILE_BYTES {
        return Err("larger than 5 MB".into());
    }
    if size > limit {
        return Err("over the 20 MB limit for all files".into());
    }

    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(unreadable)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        options.mode(metadata.mode() & 0o777);
    }
    let mut copy = options.open(&target).map_err(unreadable)?;
    if let Err(error) = copy.write_all(&bytes) {
        let _ = std::fs::remove_file(&target);
        return Err(unreadable(error));
    }
    *remaining -= size;
    Ok(())
}

/// The lines shown above a setup action's output.
pub fn summary(environment: &WorktreeEnvironment) -> Option<String> {
    let mut lines = Vec::new();
    if let (Some(first), Some(last)) = (environment.ports.first(), environment.ports.last()) {
        lines.push(if first == last {
            format!("Port {first} (ZUSE_PORT)")
        } else {
            format!("Ports {first}-{last} (ZUSE_PORT={first})")
        });
    }
    let copied: Vec<&str> = environment
        .files
        .iter()
        .filter(|file| file.skipped.is_none())
        .map(|file| file.path.as_str())
        .collect();
    if !copied.is_empty() {
        lines.push(format!("Copied {}", copied.join(", ")));
    }
    for file in &environment.files {
        if let Some(reason) = &file.skipped {
            lines.push(format!("Skipped {}: {reason}", file.path));
        }
    }
    (!lines.is_empty()).then(|| {
        lines
            .iter()
            .map(|line| format!("\x1b[2m{line}\x1b[0m\r\n"))
            .collect()
    })
}

#[cfg(test)]
#[path = "worktree_environment/tests.rs"]
mod tests;
