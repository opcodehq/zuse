//! Reference-compatible cleanup of cloud-owned local repository projections.
//! Catalog state admits cleanup; neither a timeout nor a local request implies archive.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{BufReader, Read, Write},
    path::{Component, Path, PathBuf},
};

mod transfer;
#[cfg(test)]
pub(crate) use transfer::receive_stream;
pub use transfer::{
    Interrupted, ReceivedFile, SnapshotRequest, SnapshotResult, UpdateRequired, receive_snapshot,
    snapshot_stream, sync_once, sync_once_cancellable,
};

pub(super) fn prepare_target(path: &Path, workspace: &str) -> Result<()> {
    transfer::prepare(path, workspace).map(|_| ())
}

const MARKER: &str = ".zuse-sync.json";
const MANIFEST_LIMIT: u64 = 32 * 1024 * 1024;
#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    version: Option<u32>,
    workspace_id: String,
    #[serde(default)]
    files: Vec<Entry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pending: Vec<Entry>,
}
#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
struct Entry {
    path: String,
    hash: String,
    mode: u32,
    size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    link: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stamp: Option<String>,
}
pub use zuse_model::cloud::LocalMirrorCleanup as Cleanup;
fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 4096
        && !path.contains(['\\', '\0'])
        && path.split('/').all(|p| {
            !matches!(p, "" | "." | "..")
                && !p.eq_ignore_ascii_case(".git")
                && !p.eq_ignore_ascii_case(MARKER)
        })
}
impl Manifest {
    fn validate(&mut self, workspace: &str) -> Result<()> {
        ensure!(
            self.workspace_id == workspace,
            "This folder belongs to another cloud workspace."
        );
        ensure!(
            self.version.is_none() || self.version == Some(1),
            "Unsupported local sync manifest version."
        );
        // Older markers did not establish per-file ownership. Never infer it from the tree.
        if self.version.is_none() {
            self.files.clear();
            self.pending.clear();
        }
        for (index, list) in [&self.files, &self.pending].into_iter().enumerate() {
            let mut paths = HashSet::new();
            for f in list {
                ensure!(
                    valid_path(&f.path) && paths.insert(f.path.as_str()),
                    "Invalid local sync ownership path."
                );
                ensure!(
                    f.hash.len() == 64
                        && f.hash
                            .bytes()
                            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                        && f.mode <= 0o777
                        && f.size <= 9_007_199_254_740_991,
                    "Invalid local sync file metadata."
                );
                ensure!(
                    f.link
                        .as_ref()
                        .is_none_or(|s| !s.contains('\0') && f.size == 0),
                    "Invalid local sync link."
                );
                ensure!(
                    f.stamp.as_ref().is_none_or(|s| !s.is_empty()
                        && s.len() <= 256
                        && s.bytes().all(|b| b.is_ascii_digit() || b == b':')),
                    "Invalid local sync source stamp."
                );
            }
            // A pending journal is the union of old and new paths, including
            // file/directory replacements. Cleanup refuses every pending journal.
            if index == 1 {
                continue;
            }
            for f in list {
                let mut parent = Path::new(&f.path).parent();
                while let Some(p) = parent.filter(|p| !p.as_os_str().is_empty()) {
                    ensure!(
                        !paths.contains(p.to_str().unwrap()),
                        "Conflicting local sync ownership paths."
                    );
                    parent = p.parent();
                }
            }
        }
        Ok(())
    }
}

/// Discover only the reference's managed default tree, never arbitrary home folders.
/// Stop at a marker: checkout files are not another registry to traverse.
pub fn discover(base: &Path, workspace: &str) -> Result<Vec<PathBuf>> {
    Ok(discover_all(base)?.remove(workspace).unwrap_or_default())
}

/// Every managed folder, by owning workspace. One walk answers for any number of
/// workspaces, so callers with several must not repeat it.
fn discover_all(base: &Path) -> Result<HashMap<String, Vec<PathBuf>>> {
    let mut stack = vec![(base.to_owned(), 0)];
    let mut roots = HashMap::<_, Vec<_>>::new();
    let mut visited = 0;
    while let Some((path, depth)) = stack.pop() {
        let Some(dir) = unix::Dir::optional(&path)? else {
            continue;
        };
        visited += 1;
        ensure!(
            visited <= 50_000 && depth <= 64,
            "Local sync folder discovery exceeded its limit."
        );
        if let Some(file) = dir.optional_file(MARKER)? {
            let raw: serde_json::Value =
                parse_manifest(file).context("Invalid local sync ownership marker.")?;
            if let Some(workspace) = raw["workspaceId"].as_str() {
                roots.entry(workspace.to_owned()).or_default().push(path);
            }
            continue;
        }
        for entry in fs::read_dir(&path)? {
            let entry = entry?;
            if entry.file_type()?.is_dir()
                && !entry
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".zuse-sync-cache")
            {
                stack.push((entry.path(), depth + 1));
            }
        }
    }
    Ok(roots)
}

pub fn cleanup_default(base: &Path, workspace: &str) -> Cleanup {
    cleanup_default_checked(base, workspace, &|| false)
}
fn cleanup_default_checked(base: &Path, workspace: &str, cancelled: &dyn Fn() -> bool) -> Cleanup {
    cleanup_all_checked(&discover_all(base), workspace, &HashSet::new(), cancelled)
}
fn cleanup_all_checked(
    discovered: &Result<HashMap<String, Vec<PathBuf>>>,
    workspace: &str,
    registered: &HashSet<PathBuf>,
    cancelled: &dyn Fn() -> bool,
) -> Cleanup {
    let mut status = Cleanup {
        state: "complete".into(),
        ..Cleanup::default()
    };
    let result = (|| {
        let mut roots = registered.clone();
        match discovered {
            Ok(found) => roots.extend(found.get(workspace).into_iter().flatten().cloned()),
            Err(error) => bail!("{error}"),
        }
        for root in roots {
            ensure!(!cancelled(), "Cleanup interrupted.");
            let (removed, preserved) = cleanup_checked(&root, workspace, cancelled)?;
            status.removed += removed;
            status.preserved += preserved;
        }
        Ok::<_, anyhow::Error>(())
    })();
    if let Err(error) = result {
        status.state = "error".into();
        status.error = Some(format!("Local mirror preserved: {error}"));
    }
    status
}

/// Manifests reach megabytes and `from_reader` pulls one byte at a time, so an
/// unbuffered file costs a system call per byte.
fn parse_manifest(file: impl Read) -> serde_json::Result<serde_json::Value> {
    serde_json::from_reader(BufReader::with_capacity(
        64 * 1024,
        file.take(MANIFEST_LIMIT + 1),
    ))
}

fn read_manifest(dir: &unix::Dir, workspace: &str) -> Result<Manifest> {
    let file = dir
        .optional_file(MARKER)?
        .context("Missing local sync ownership marker.")?;
    ensure!(
        file.metadata()?.len() <= MANIFEST_LIMIT,
        "Local sync ownership marker is too large."
    );
    let mut raw = parse_manifest(file)?;
    ensure!(raw.is_object(), "Invalid local sync ownership marker.");
    if raw.get("version").is_none() {
        raw["files"] = serde_json::json!([]);
        raw["pending"] = serde_json::json!([]);
    }
    let mut manifest: Manifest = serde_json::from_value(raw)?;
    manifest.validate(workspace)?;
    Ok(manifest)
}

/// Caller must stop/join the workspace sync operation before taking its cleanup gate.
/// Descriptor-relative operations refuse symlink ancestors, including the root.
pub fn cleanup(root: &Path, workspace: &str) -> Result<(usize, usize)> {
    cleanup_checked(root, workspace, &|| false)
}
fn cleanup_checked(
    root: &Path,
    workspace: &str,
    cancelled: &dyn Fn() -> bool,
) -> Result<(usize, usize)> {
    let dir = unix::Dir::optional(root)?;
    let mut manifest = if let Some(dir) = &dir {
        Some(read_manifest(dir, workspace)?)
    } else {
        None
    };
    ensure!(
        manifest.as_ref().is_none_or(|m| m.pending.is_empty()),
        "Snapshot publication was interrupted. Sync the workspace before cleanup."
    );
    // Preflight cache ownership before changing either tree, including a missing checkout.
    let mut cache_path = root.as_os_str().to_os_string();
    cache_path.push(".zuse-sync-cache");
    let cache = PathBuf::from(cache_path);
    let cache_dir = unix::Dir::optional(&cache)?;
    if let Some(cache_dir) = &cache_dir {
        read_manifest(cache_dir, workspace)?;
    }
    let Some(dir) = dir else {
        ensure!(!cancelled(), "Cleanup interrupted.");
        if let Some(cache_dir) = cache_dir {
            purge_cache(&cache_dir, &cache, workspace)?;
        }
        return Ok((0, 0));
    };
    let mut manifest = manifest.take().unwrap();
    let mut removed = HashSet::new();
    let mut directories = HashSet::new();
    for file in &manifest.files {
        ensure!(!cancelled(), "Cleanup interrupted.");
        if unix::remove_unchanged(&dir, file, cancelled)? {
            removed.insert(file.path.clone());
            let mut parent = Path::new(&file.path).parent();
            while let Some(p) = parent.filter(|p| !p.as_os_str().is_empty()) {
                directories.insert(p.to_owned());
                parent = p.parent();
            }
        }
    }
    let mut directories: Vec<_> = directories.into_iter().collect();
    directories.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
    for parent in directories {
        dir.remove_empty(&parent)?;
    }
    let count = removed.len();
    manifest.files.retain(|f| !removed.contains(&f.path));
    let preserved = manifest.files.len();
    ensure!(!cancelled(), "Cleanup interrupted.");
    if count > 0 {
        dir.write_manifest(&manifest)?;
    }
    if let Some(cache_dir) = cache_dir {
        purge_cache(&cache_dir, &cache, workspace)?;
    }
    if fs::read_dir(root)?.all(|e| e.is_ok_and(|e| e.file_name() == MARKER)) {
        dir.unlink(Path::new(MARKER), false)?;
        unix::remove_root(root)?;
    }
    Ok((count, preserved))
}

// Keep proof of cache ownership until all payload removal succeeds. A failed
// unlink/rmdir must remain retryable after process restart.
fn purge_cache(dir: &unix::Dir, path: &Path, workspace: &str) -> Result<()> {
    purge_cache_with(dir, path, workspace, unix::remove_root)
}
fn purge_cache_with(
    dir: &unix::Dir,
    path: &Path,
    workspace: &str,
    retire: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    let manifest = read_manifest(dir, workspace)?;
    dir.remove_contents(path, true)?;
    dir.unlink(Path::new(MARKER), false)?;
    if let Err(error) = retire(path) {
        let _ = dir.write_manifest(&manifest);
        return Err(error);
    }
    Ok(())
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::{
        ffi::CString,
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::{ffi::OsStrExt, fs::MetadataExt},
        },
    };
    pub struct Dir(pub(super) File);
    pub(super) fn name(path: &Path) -> Result<CString> {
        Ok(CString::new(path.as_os_str().as_bytes())?)
    }
    pub(super) fn openat(parent: &File, path: &Path, flags: i32) -> std::io::Result<File> {
        let path = name(path).map_err(std::io::Error::other)?;
        let fd = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                path.as_ptr(),
                flags | libc::O_CLOEXEC | libc::O_NOFOLLOW,
                0o600,
            )
        };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(unsafe { File::from_raw_fd(fd) })
    }
    impl Dir {
        pub fn optional(path: &Path) -> Result<Option<Self>> {
            ensure!(path.is_absolute(), "Local sync paths must be absolute.");
            let mut dir = Self(File::open("/")?);
            for component in path.components() {
                match component {
                    Component::RootDir => {}
                    Component::Normal(p) => {
                        match openat(&dir.0, Path::new(p), libc::O_RDONLY | libc::O_DIRECTORY) {
                            Ok(file) => dir = Self(file),
                            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                            Err(_) => bail!(
                                "Local sync cleanup refused a non-directory or symlink ancestor."
                            ),
                        }
                    }
                    _ => bail!("Invalid local sync directory."),
                }
            }
            Ok(Some(dir))
        }
        pub(super) fn parent(&self, path: &Path) -> Result<(Self, PathBuf)> {
            let mut dir = Self(self.0.try_clone()?);
            let mut parts = path.components().peekable();
            while let Some(Component::Normal(p)) = parts.next() {
                if parts.peek().is_none() {
                    return Ok((dir, PathBuf::from(p)));
                }
                dir = Self(openat(
                    &dir.0,
                    Path::new(p),
                    libc::O_RDONLY | libc::O_DIRECTORY,
                )?);
            }
            bail!("Invalid local sync file path.")
        }
        pub fn optional_file(&self, path: &str) -> Result<Option<File>> {
            match openat(&self.0, Path::new(path), libc::O_RDONLY | libc::O_NONBLOCK) {
                Ok(f) => {
                    ensure!(
                        f.metadata()?.is_file(),
                        "Local sync marker is not a regular file."
                    );
                    Ok(Some(f))
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e.into()),
            }
        }
        pub fn unlink(&self, path: &Path, directory: bool) -> Result<()> {
            let (parent, leaf) = self.parent(path)?;
            let leaf = name(&leaf)?;
            if unsafe {
                libc::unlinkat(
                    parent.0.as_raw_fd(),
                    leaf.as_ptr(),
                    if directory { libc::AT_REMOVEDIR } else { 0 },
                )
            } != 0
            {
                return Err(std::io::Error::last_os_error().into());
            }
            Ok(())
        }
        pub fn remove_empty(&self, path: &Path) -> Result<()> {
            match self.unlink(path, true) {
                Ok(()) => Ok(()),
                Err(e)
                    if e.downcast_ref::<std::io::Error>().is_some_and(|e| {
                        matches!(
                            e.raw_os_error(),
                            Some(libc::ENOENT | libc::ENOTEMPTY | libc::EEXIST | libc::ENOTDIR)
                        )
                    }) =>
                {
                    Ok(())
                }
                Err(e) => Err(e),
            }
        }
        pub fn write_manifest(&self, manifest: &Manifest) -> Result<()> {
            let temporary = PathBuf::from(format!(".zuse-sync-{}.tmp", uuid::Uuid::new_v4()));
            let mut file = openat(
                &self.0,
                &temporary,
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
            )?;
            let result = (|| {
                serde_json::to_writer(&mut file, manifest)?;
                file.flush()?;
                file.sync_all()?;
                let from = name(&temporary)?;
                let to = name(Path::new(MARKER))?;
                ensure!(
                    unsafe {
                        libc::renameat(
                            self.0.as_raw_fd(),
                            from.as_ptr(),
                            self.0.as_raw_fd(),
                            to.as_ptr(),
                        )
                    } == 0,
                    "Could not commit local sync ownership marker."
                );
                self.0.sync_all()?;
                Ok(())
            })();
            let _ = self.unlink(&temporary, false);
            result
        }
        pub fn remove_contents(&self, path: &Path, keep_marker: bool) -> Result<()> {
            for entry in fs::read_dir(path)? {
                let entry = entry?;
                let leaf = PathBuf::from(entry.file_name());
                if keep_marker && leaf == Path::new(MARKER) {
                    continue;
                }
                match openat(&self.0, &leaf, libc::O_RDONLY | libc::O_DIRECTORY) {
                    Ok(child) => {
                        Self(child).remove_contents(&entry.path(), false)?;
                        self.unlink(&leaf, true)?;
                    }
                    Err(e) if matches!(e.raw_os_error(), Some(libc::ENOTDIR | libc::ELOOP)) => {
                        self.unlink(&leaf, false)?
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.into()),
                }
            }
            Ok(())
        }
    }
    fn signature(m: &fs::Metadata) -> (u64, u64, u64, i64, i64, i64, i64, u32) {
        (
            m.dev(),
            m.ino(),
            m.len(),
            m.mtime(),
            m.mtime_nsec(),
            m.ctime(),
            m.ctime_nsec(),
            m.mode(),
        )
    }
    pub fn remove_unchanged(
        root: &Dir,
        entry: &Entry,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<bool> {
        let (parent, leaf) = match root.parent(Path::new(&entry.path)) {
            Ok(p) => p,
            Err(_) => return Ok(false), // A changed/removed parent is local work, not deletion permission.
        };
        let leaf_name = name(&leaf)?;
        let mut before: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe {
            libc::fstatat(
                parent.0.as_raw_fd(),
                leaf_name.as_ptr(),
                &mut before,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } != 0
        {
            let e = std::io::Error::last_os_error();
            if e.kind() == std::io::ErrorKind::NotFound {
                return Ok(false);
            }
            return Err(e.into());
        }
        if let Some(link) = &entry.link {
            if before.st_mode & libc::S_IFMT != libc::S_IFLNK {
                return Ok(false);
            }
            let mut target = vec![0; link.len() + 1];
            let n = unsafe {
                libc::readlinkat(
                    parent.0.as_raw_fd(),
                    leaf_name.as_ptr(),
                    target.as_mut_ptr().cast(),
                    target.len(),
                )
            };
            if n < 0 || &target[..n as usize] != link.as_bytes() {
                return Ok(false);
            }
        } else {
            if before.st_mode & libc::S_IFMT != libc::S_IFREG {
                return Ok(false);
            }
            let mut file = openat(&parent.0, &leaf, libc::O_RDONLY | libc::O_NONBLOCK)?;
            let metadata = file.metadata()?;
            if metadata.mode() & 0o777 != entry.mode || metadata.len() != entry.size {
                return Ok(false);
            }
            let mut hash = Sha256::new();
            let mut bytes = [0; 65536];
            let mut read = 0;
            loop {
                ensure!(!cancelled(), "Cleanup interrupted.");
                let n = file.read(&mut bytes)?;
                if n == 0 {
                    break;
                }
                read += n as u64;
                if read > entry.size {
                    return Ok(false);
                }
                hash.update(&bytes[..n]);
            }
            if read != entry.size
                || format!("{:x}", hash.finalize()) != entry.hash
                || signature(&metadata) != signature(&file.metadata()?)
            {
                return Ok(false);
            }
        }
        let mut after: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe {
            libc::fstatat(
                parent.0.as_raw_fd(),
                leaf_name.as_ptr(),
                &mut after,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } != 0
        {
            return Ok(false);
        }
        // Identity and nanosecond mutation times protect against replacement during hashing.
        if before.st_dev != after.st_dev
            || before.st_ino != after.st_ino
            || before.st_size != after.st_size
            || before.st_mode != after.st_mode
            || before.st_mtime != after.st_mtime
            || before.st_ctime != after.st_ctime
            || before.st_mtime_nsec != after.st_mtime_nsec
            || before.st_ctime_nsec != after.st_ctime_nsec
        {
            return Ok(false);
        }
        // A second descriptor signature check above protects in-place edits; unlink never follows a link.
        ensure!(!cancelled(), "Cleanup interrupted.");
        parent.unlink(&leaf, false)?;
        Ok(true)
    }
    pub fn remove_root(root: &Path) -> Result<()> {
        let parent = Dir::optional(root.parent().context("Invalid local sync root.")?)?
            .context("Missing local sync parent.")?;
        parent.unlink(
            Path::new(root.file_name().context("Invalid local sync root.")?),
            true,
        )
    }
}

/// One cleanup operation per authenticated workspace. Catalog reads never wait
/// for file hashing, and repeated reads do not restart failed/completed work.
#[derive(Clone)]
pub struct Manager {
    base: PathBuf,
    records: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<(String, String), Record>>>,
    gate: std::sync::Arc<tokio::sync::Mutex<()>>,
    roots: std::sync::Arc<
        std::sync::Mutex<std::collections::HashMap<(String, String), HashSet<PathBuf>>>,
    >,
    /// Cleanups waiting for the gate. One pass takes them all.
    queue: std::sync::Arc<std::sync::Mutex<Vec<Queued>>>,
    /// The chats with a folder here when this app started.
    found: std::sync::Arc<tokio::sync::OnceCell<HashSet<String>>>,
    /// Chats looked up since they left the list of open ones.
    looked_up: std::sync::Arc<std::sync::Mutex<HashSet<(String, String)>>>,
    #[cfg(test)]
    scans: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}
struct Queued {
    key: (String, String),
    cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
}
struct Record {
    status: Cleanup,
    cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
}
impl Manager {
    pub fn new(base: PathBuf) -> Self {
        Self {
            base,
            records: Default::default(),
            gate: Default::default(),
            roots: Default::default(),
            queue: Default::default(),
            found: Default::default(),
            looked_up: Default::default(),
            #[cfg(test)]
            scans: Default::default(),
        }
    }
    pub(crate) fn register_root(&self, account: &str, workspace: &str, root: PathBuf) {
        self.roots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry((account.into(), workspace.into()))
            .or_default()
            .insert(root);
    }
    /// The chats that have something on this computer, `here` or a folder, and
    /// are not among the `open` ones, less those already dealt with.
    pub(super) async fn left(
        &self,
        account: &str,
        mut here: HashSet<String>,
        open: &[String],
    ) -> HashSet<String> {
        use std::sync::PoisonError;
        let found = self
            .found
            .get_or_init(|| async {
                let base = self.base.clone();
                tokio::task::spawn_blocking(move || {
                    discover_all(&base)
                        .map(|roots| roots.into_keys().collect())
                        .unwrap_or_default()
                })
                .await
                .unwrap_or_default()
            })
            .await;
        here.extend(found.iter().cloned());
        here.extend(
            self.roots
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .keys()
                .filter(|(owner, _)| owner == account)
                .map(|(_, workspace)| workspace.clone()),
        );
        let mut looked_up = self
            .looked_up
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for workspace in open {
            here.remove(workspace);
            looked_up.remove(&(account.to_owned(), workspace.clone()));
        }
        let records = self.records.lock().unwrap_or_else(PoisonError::into_inner);
        here.retain(|workspace| {
            let key = (account.to_owned(), workspace.clone());
            !looked_up.contains(&key) && !records.contains_key(&key)
        });
        here
    }
    pub(super) fn looked_up(&self, account: &str, workspaces: &HashSet<String>) {
        self.looked_up
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend(
                workspaces
                    .iter()
                    .map(|workspace| (account.to_owned(), workspace.clone())),
            );
    }
    pub(crate) fn base(&self) -> &Path {
        &self.base
    }
    pub(crate) async fn sync_guard(
        &self,
        account: &str,
        workspace: &str,
    ) -> Result<tokio::sync::OwnedMutexGuard<()>> {
        let guard = self.gate.clone().lock_owned().await;
        ensure!(
            !self
                .records
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .contains_key(&(account.into(), workspace.into())),
            "This workspace is archived or being deleted."
        );
        Ok(guard)
    }
    pub fn observe(
        &self,
        account: &str,
        workspace: &str,
        admitted: bool,
        retry: bool,
    ) -> Option<Cleanup> {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        let key = (account.to_owned(), workspace.to_owned());
        let mut records = self
            .records
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !admitted {
            if let Some(record) = records.remove(&key) {
                record.cancelled.store(true, Ordering::SeqCst);
            }
            return None;
        }
        if let Some(record) = records.get(&key) {
            if !retry || record.status.state == "pending" {
                return Some(record.status.clone());
            }
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        records.insert(
            key.clone(),
            Record {
                status: Cleanup::pending(),
                cancelled: cancelled.clone(),
            },
        );
        let first = {
            let mut queue = self
                .queue
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            queue.push(Queued { key, cancelled });
            queue.len() == 1
        };
        // Whoever starts a batch schedules its pass; later arrivals join it until
        // the pass takes the queue.
        if first {
            let this = self.clone();
            tokio::spawn(async move {
                // Wait here, not on a blocking thread: the runtime caps those, and
                // waiting cleanups would stall everything else that needs one.
                let gate = this.gate.clone().lock_owned().await;
                let _ = tokio::task::spawn_blocking(move || {
                    let _gate = gate;
                    this.clean_queued();
                })
                .await;
            });
        }
        Some(Cleanup::pending())
    }
    /// Caller holds the gate. Sync is refused for every queued workspace, so the
    /// folders found here cannot gain a new owner while the batch runs.
    fn clean_queued(&self) {
        use std::sync::{Arc, PoisonError, atomic::Ordering};
        let queued =
            std::mem::take(&mut *self.queue.lock().unwrap_or_else(PoisonError::into_inner));
        #[cfg(test)]
        self.scans.fetch_add(1, Ordering::SeqCst);
        let discovered = discover_all(&self.base);
        for Queued { key, cancelled } in queued {
            let roots = self
                .roots
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&key)
                .cloned()
                .unwrap_or_default();
            let result = cleanup_all_checked(&discovered, &key.1, &roots, &|| {
                cancelled.load(Ordering::SeqCst)
            });
            let mut records = self.records.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(record) = records.get_mut(&key)
                && Arc::ptr_eq(&record.cancelled, &cancelled)
                && !cancelled.load(Ordering::SeqCst)
            {
                record.status = result;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};
    fn entry(root: &Path, path: &str, bytes: &[u8]) -> Entry {
        let target = root.join(path);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(&target, bytes).unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
        Entry {
            path: path.into(),
            hash: format!("{:x}", Sha256::digest(bytes)),
            mode: 0o644,
            size: bytes.len() as u64,
            link: None,
            stamp: None,
        }
    }
    fn marker(root: &Path, workspace: &str, files: Vec<Entry>) {
        fs::create_dir_all(root).unwrap();
        fs::write(
            root.join(MARKER),
            serde_json::to_vec(&Manifest {
                version: Some(1),
                workspace_id: workspace.into(),
                files,
                pending: vec![],
            })
            .unwrap(),
        )
        .unwrap();
    }
    #[test]
    fn archive_removes_unchanged_owned_files_and_cache_preserving_edits_and_extras() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap().join("repo");
        fs::create_dir(&root).unwrap();
        let files = vec![
            entry(&root, "src/clean", "saved".as_bytes()),
            entry(&root, "src/edited", b"saved"),
            entry(&root, "mode", b"saved"),
        ];
        marker(&root, "ws", files);
        fs::write(root.join("src/edited"), b"local work").unwrap();
        fs::set_permissions(root.join("mode"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(root.join("extra"), b"local only").unwrap();
        let cache = tmp
            .path()
            .canonicalize()
            .unwrap()
            .join("repo.zuse-sync-cache");
        marker(&cache, "ws", vec![]);
        fs::create_dir(cache.join("objects")).unwrap();
        fs::write(cache.join("objects/ciphertext"), b"download").unwrap();
        let outside = tmp.path().canonicalize().unwrap().join("outside");
        fs::write(&outside, b"unrelated").unwrap();
        symlink(&outside, cache.join("external-link")).unwrap();
        assert_eq!(cleanup(&root, "ws").unwrap(), (1, 2));
        assert!(!root.join("src/clean").exists());
        assert_eq!(fs::read(root.join("src/edited")).unwrap(), b"local work");
        assert!(root.join("extra").exists());
        assert!(!cache.exists());
        assert_eq!(fs::read(outside).unwrap(), b"unrelated");
        assert_eq!(
            read_manifest(&unix::Dir::optional(&root).unwrap().unwrap(), "ws")
                .unwrap()
                .files
                .len(),
            2
        );
        assert_eq!(cleanup(&root, "ws").unwrap(), (0, 2));
    }
    #[test]
    fn foreign_pending_and_invalid_manifests_preserve_every_byte() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap().join("repo");
        fs::create_dir(&root).unwrap();
        let f = entry(&root, "file", b"saved");
        marker(&root, "other", vec![f.clone()]);
        assert!(cleanup(&root, "ws").is_err());
        marker(&root, "ws", vec![f.clone()]);
        let mut m = read_manifest(&unix::Dir::optional(&root).unwrap().unwrap(), "ws").unwrap();
        m.pending = vec![f.clone()];
        fs::write(root.join(MARKER), serde_json::to_vec(&m).unwrap()).unwrap();
        assert!(cleanup(&root, "ws").is_err());
        m.pending.clear();
        m.files[0].path = "../outside".into();
        fs::write(root.join(MARKER), serde_json::to_vec(&m).unwrap()).unwrap();
        assert!(cleanup(&root, "ws").is_err());
        assert_eq!(fs::read(root.join("file")).unwrap(), b"saved");
    }
    #[test]
    fn symlink_roots_and_parents_never_authorize_external_deletion() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tmp.path().canonicalize().unwrap().join("outside");
        fs::create_dir(&outside).unwrap();
        let f = entry(&outside, "file", b"outside");
        marker(&outside, "ws", vec![f.clone()]);
        let alias = tmp.path().canonicalize().unwrap().join("alias");
        symlink(&outside, &alias).unwrap();
        assert!(cleanup(&alias, "ws").is_err());
        let root = tmp.path().canonicalize().unwrap().join("repo");
        marker(
            &root,
            "ws",
            vec![Entry {
                path: "linked/file".into(),
                ..f
            }],
        );
        symlink(&outside, root.join("linked")).unwrap();
        assert_eq!(cleanup(&root, "ws").unwrap(), (0, 1));
        assert_eq!(fs::read(outside.join("file")).unwrap(), b"outside");
    }

    #[test]
    fn many_archived_workspaces_share_one_scan_and_leave_blocking_threads_free() {
        let temp = tempfile::tempdir().unwrap();
        // macOS temp folders sit behind a symlink, which discovery refuses.
        let base = temp.path().canonicalize().unwrap().join("mirrors");
        for workspace in ["workspace-3", "workspace-250", "active"] {
            let root = base.join("repo").join(workspace);
            let files = vec![entry(&root, "src/lib.rs", workspace.as_bytes())];
            marker(&root, workspace, files);
        }
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(2)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let manager = Manager::new(base.clone());
            let gate = manager.gate.clone().lock_owned().await;
            for index in 0..300 {
                manager.observe("account", &format!("workspace-{index}"), true, false);
            }
            // Unarchived while it waited: its files must survive the batch.
            manager.observe("account", "workspace-250", false, false);
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            let free = tokio::time::timeout(
                std::time::Duration::from_secs(5),
                tokio::task::spawn_blocking(|| ()),
            )
            .await;
            // Release before asserting so a failure cannot hang runtime shutdown.
            drop(gate);
            assert!(
                free.is_ok(),
                "queued cleanups occupied every blocking thread"
            );
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                for index in (0..300).filter(|index| *index != 250) {
                    let workspace = format!("workspace-{index}");
                    while manager
                        .observe("account", &workspace, true, false)
                        .is_none_or(|status| status.state != "complete")
                    {
                        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                    }
                }
            })
            .await
            .expect("queued cleanups finish once the gate is released");
            assert_eq!(manager.scans.load(std::sync::atomic::Ordering::SeqCst), 1);
            let done = manager.observe("account", "workspace-3", true, false);
            assert_eq!(done.unwrap().removed, 1);
        });
        assert!(!base.join("repo/workspace-3").exists());
        assert!(base.join("repo/workspace-250/src/lib.rs").exists());
        assert!(base.join("repo/active/src/lib.rs").exists());
    }

    #[test]
    fn manifests_are_read_in_blocks() {
        struct Counted<'a>(&'a [u8], &'a std::cell::Cell<usize>);
        impl Read for Counted<'_> {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                self.1.set(self.1.get() + 1);
                self.0.read(buffer)
            }
        }
        let json = serde_json::to_vec(&serde_json::json!({
            "workspaceId": "ws", "padding": "x".repeat(1024 * 1024),
        }))
        .unwrap();
        let reads = std::cell::Cell::new(0);
        parse_manifest(Counted(&json, &reads)).unwrap();
        assert!(reads.get() < 64, "{} reads for 1 MiB", reads.get());
    }
}
