//! Durable checkout checkpoints. Conversation documents and branches are retained.
use crate::EngineError;
mod leftovers;
mod owners;
mod review;
pub(crate) use leftovers::folder_size;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    ffi::{OsStr, OsString},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    process::Stdio,
    time::Duration,
};

/// How often the age limit looks for archives that became old enough.
const AGE_CHECK: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Clone)]
pub struct Archives {
    root: PathBuf,
    managed: PathBuf,
    changes: std::sync::Arc<tokio::sync::watch::Sender<u64>>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    Prepared,
    Removed,
    Restoring,
    Restored,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckoutArchive {
    pub version: u32,
    pub checkout: PathBuf,
    pub repo: PathBuf,
    pub common_dir: PathBuf,
    pub head: String,
    pub branch: Option<String>,
    pub checkpoint: String,
    pub reference: String,
    pub phase: Phase,
    pub changed_paths: Vec<String>,
    generation: String,
    retained: Vec<PathBuf>,
    /// The chats whose files these are. Empty in archives from before this.
    #[serde(default)]
    chats: Vec<String>,
    #[serde(default)]
    archived_at: Option<chrono::DateTime<chrono::Utc>>,
    /// Large files were removed to free space, so restoring says so.
    #[serde(default)]
    cleared: bool,
}
impl CheckoutArchive {
    fn valid_for(&self, checkout: &Path) -> bool {
        self.version == 1
            && self.checkout == checkout
            && safe_relative(Path::new(&self.generation))
            && !self.generation.contains(std::path::MAIN_SEPARATOR)
            && self.retained.iter().all(|path| safe_relative(path))
    }
}
#[derive(Serialize, Deserialize)]
struct ManagedCheckout {
    checkout: PathBuf,
    repo: PathBuf,
    common_dir: PathBuf,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveOutcome {
    pub storage_reclaimed: bool,
    pub checkpoint: Option<String>,
    pub changed_paths: Vec<String>,
    pub notice: Option<String>,
}
impl ArchiveOutcome {
    pub(crate) fn retained(notice: &str) -> Self {
        Self {
            storage_reclaimed: false,
            checkpoint: None,
            changed_paths: vec![],
            notice: Some(notice.into()),
        }
    }
    fn checkpoint(record: &CheckoutArchive, notice: Option<String>) -> Self {
        Self {
            storage_reclaimed: record.phase == Phase::Removed,
            checkpoint: Some(record.checkpoint.clone()),
            changed_paths: record.changed_paths.clone(),
            notice,
        }
    }
}
fn error(message: impl Into<String>) -> EngineError {
    EngineError::Other(message.into())
}
fn key(path: &Path) -> String {
    format!("{:x}", Sha256::digest(path.as_os_str().as_encoded_bytes()))
}
fn reference_prefix(checkout: &Path) -> String {
    format!("refs/zuse/archive/{}/", key(checkout))
}
/// The real path, also of a folder that is gone but whose parent is not.
fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path)
        .or_else(|err| match (path.parent(), path.file_name()) {
            (Some(parent), Some(name)) => {
                std::fs::canonicalize(parent).map(|parent| parent.join(name))
            }
            _ => Err(err),
        })
        .unwrap_or_else(|_| path.to_path_buf())
}
fn safe_relative(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}
fn cache_path(path: &Path) -> bool {
    path.components().any(|part| {
        matches!(
            part.as_os_str().to_str(),
            Some(
                "node_modules"
                    | "target"
                    | "dist"
                    | "build"
                    | ".next"
                    | ".nuxt"
                    | ".cache"
                    | ".turbo"
                    | ".venv"
                    | "venv"
                    | "__pycache__"
                    | "coverage"
                    | ".gradle"
                    | "DerivedData"
                    | ".build"
            )
        )
    })
}
/// A folder inside retained files that tools rebuild on their own. Narrower
/// than [`cache_path`]: here a `build` or `dist` may be the user's own work,
/// so only names no one uses for that count, or a cache that says it is one.
/// One with a checkout inside is kept: see [`holds_checkout`].
fn rebuildable_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
        && (matches!(
            path.file_name().and_then(OsStr::to_str),
            Some(
                "node_modules"
                    | "DerivedData"
                    | "__pycache__"
                    | ".next"
                    | ".nuxt"
                    | ".turbo"
                    | ".venv"
                    | ".gradle"
            )
        ) || marked_cache(path))
        && !holds_checkout(path)
}
/// Whether a repository was checked out somewhere below `dir`. It can hold
/// commits and edits nothing else has, so no tool makes it again. A folder
/// that can't be read counts as one.
fn holds_checkout(dir: &Path) -> bool {
    if std::fs::symlink_metadata(dir.join(".git")).is_ok() {
        return true;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return true;
    };
    entries.into_iter().any(|entry| {
        entry
            .and_then(|entry| Ok((entry.file_type()?.is_dir(), entry.path())))
            .map_or(true, |(is_dir, path)| is_dir && holds_checkout(&path))
    })
}
/// Whether an archive goes without the ignored `path` below `root`.
fn left_out(root: &Path, path: &Path) -> bool {
    let full = root.join(path);
    let folder = std::fs::symlink_metadata(&full).is_ok_and(|metadata| metadata.is_dir());
    cache_path(path) && !(folder && holds_checkout(&full))
}
fn marked_cache(dir: &Path) -> bool {
    let tag = dir.join("CACHEDIR.TAG");
    // Reading a pipe of that name would wait forever.
    std::fs::symlink_metadata(&tag).is_ok_and(|metadata| metadata.is_file())
        && std::fs::read(tag)
            .is_ok_and(|tag| tag.starts_with(b"Signature: 8a477f597d28d172789f06886806bc55"))
}
/// A built application needs the dependencies inside it.
fn app_bundle(path: &Path) -> bool {
    path.extension() == Some(OsStr::new("app"))
}
/// What archiving keeps from one folder: `caches` says whether to leave
/// rebuildable folders out, which stops applying inside an application.
fn kept_entries(dir: &Path, caches: Caches) -> std::io::Result<Vec<OsString>> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if caches == Caches::Keep || app_bundle(&path) || !rebuildable_dir(&path) {
            names.push(entry.file_name());
        }
    }
    names.sort();
    Ok(names)
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Caches {
    Keep,
    LeaveOut,
}
impl Caches {
    fn within(self, dir: &Path) -> Self {
        if app_bundle(dir) { Self::Keep } else { self }
    }
}
/// Remove the rebuildable folders below `dir`; returns how many went.
fn trim_caches(dir: &Path) -> std::io::Result<usize> {
    let mut removed = 0;
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if !entry.file_type()?.is_dir() || app_bundle(&path) {
            continue;
        }
        if rebuildable_dir(&path) {
            std::fs::remove_dir_all(&path)?;
            removed += 1;
        } else {
            removed += trim_caches(&path)?;
        }
    }
    Ok(removed)
}
async fn git(cwd: &Path, args: &[&OsStr], index: Option<&Path>) -> Result<Vec<u8>, EngineError> {
    let mut cmd = tokio::process::Command::new("git");
    cmd.current_dir(cwd)
        .args(args)
        .stdin(Stdio::null())
        .kill_on_drop(true);
    if let Some(index) = index {
        cmd.env("GIT_INDEX_FILE", index);
    }
    let output = tokio::time::timeout(Duration::from_secs(120), cmd.output())
        .await
        .map_err(|_| {
            error("Archive Git operation timed out. The saved checkpoint is retained.")
        })??;
    if !output.status.success() {
        return Err(error(format!(
            "Archive Git operation: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(output.stdout)
}
async fn write_tree(cwd: &Path, index: &Path) -> Result<String, EngineError> {
    let tree = git(cwd, &[OsStr::new("write-tree")], Some(index)).await?;
    Ok(String::from_utf8(tree)
        .map_err(|_| error("Invalid checkpoint tree."))?
        .trim()
        .into())
}
async fn text(cwd: &Path, args: &[&str]) -> Result<String, EngineError> {
    Ok(
        String::from_utf8(git(cwd, &args.iter().map(OsStr::new).collect::<Vec<_>>(), None).await?)
            .map_err(|_| error("Git returned an invalid archive identity."))?
            .trim()
            .to_owned(),
    )
}
fn paths(bytes: &[u8]) -> Result<Vec<PathBuf>, EngineError> {
    bytes
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|bytes| {
            #[cfg(unix)]
            let path = {
                use std::os::unix::ffi::OsStringExt;
                PathBuf::from(OsString::from_vec(bytes.to_vec()))
            };
            #[cfg(not(unix))]
            let path = PathBuf::from(
                String::from_utf8(bytes.to_vec())
                    .map_err(|_| error("A file name cannot be represented on this computer."))?,
            );
            if !safe_relative(&path) {
                return Err(error("Git returned a path outside the archived checkout."));
            }
            Ok(path)
        })
        .collect()
}
fn durable_json(path: &Path, value: &impl Serialize) -> Result<(), EngineError> {
    let parent = path
        .parent()
        .ok_or_else(|| error("Archive storage has no parent."))?;
    private_dir(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer_pretty(&mut file, value).map_err(|err| error(err.to_string()))?;
    file.write_all(b"\n")?;
    file.as_file().sync_all()?;
    file.persist(path)
        .map_err(|err| EngineError::Io(err.error))?;
    sync_dir(parent)?;
    Ok(())
}
fn private_dir(path: &Path) -> Result<(), EngineError> {
    std::fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}
fn sync_dir(path: &Path) -> Result<(), EngineError> {
    #[cfg(unix)]
    std::fs::File::open(path)?.sync_all()?;
    Ok(())
}
fn digest(path: &Path) -> Result<Vec<u8>, EngineError> {
    let mut file = std::fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut chunk = [0u8; 65536];
    loop {
        let size = file.read(&mut chunk)?;
        if size == 0 {
            break;
        }
        hash.update(&chunk[..size]);
    }
    Ok(hash.finalize().to_vec())
}
/// Merge only identical existing entries; never overwrite newer work during restore.
fn copy_tree(source: &Path, target: &Path, caches: Caches) -> Result<(), EngineError> {
    let caches = caches.within(source);
    let metadata = std::fs::symlink_metadata(source)?;
    if let Ok(existing) = std::fs::symlink_metadata(target) {
        if metadata.is_dir() && existing.is_dir() {
            for name in kept_entries(source, caches)? {
                copy_tree(&source.join(&name), &target.join(&name), caches)?;
            }
            sync_dir(target)?;
            return Ok(());
        }
        let same = if metadata.file_type().is_symlink() && existing.file_type().is_symlink() {
            std::fs::read_link(source)? == std::fs::read_link(target)?
        } else if metadata.is_file() && existing.is_file() {
            metadata.len() == existing.len() && digest(source)? == digest(target)?
        } else {
            false
        };
        return if same {
            Ok(())
        } else {
            Err(error(format!(
                "Restore would overwrite {}. The archive is retained.",
                target.display()
            )))
        };
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if metadata.file_type().is_symlink() {
        let link = std::fs::read_link(source)?;
        #[cfg(unix)]
        std::os::unix::fs::symlink(link, target)?;
        #[cfg(windows)]
        {
            if source.is_dir() {
                std::os::windows::fs::symlink_dir(link, target)?;
            } else {
                std::os::windows::fs::symlink_file(link, target)?;
            }
        }
    } else if metadata.is_dir() {
        std::fs::create_dir(target)?;
        for name in kept_entries(source, caches)? {
            copy_tree(&source.join(&name), &target.join(&name), caches)?;
        }
        std::fs::set_permissions(target, metadata.permissions())?;
        sync_dir(target)?;
    } else if metadata.is_file() {
        std::fs::copy(source, target)?;
        std::fs::File::open(target)?.sync_all()?;
    } else {
        return Err(error(format!(
            "Cannot preserve special file {}. Nothing was removed.",
            source.display()
        )));
    }
    Ok(())
}
fn verify_tree(source: &Path, saved: &Path, caches: Caches) -> Result<(), EngineError> {
    let caches = caches.within(source);
    let current = std::fs::symlink_metadata(source)?;
    let prior = std::fs::symlink_metadata(saved)?;
    let same = if current.file_type().is_symlink() && prior.file_type().is_symlink() {
        std::fs::read_link(source)? == std::fs::read_link(saved)?
    } else if current.is_file() && prior.is_file() {
        current.len() == prior.len() && digest(source)? == digest(saved)?
    } else if current.is_dir() && prior.is_dir() {
        let a = kept_entries(source, caches)?;
        let b = kept_entries(saved, caches)?;
        if a != b {
            false
        } else {
            for name in a {
                verify_tree(&source.join(&name), &saved.join(name), caches)?;
            }
            true
        }
    } else {
        false
    };
    if !same {
        return Err(error(format!(
            "{} changed during archive. Nothing was removed; retry when writes stop.",
            source.display()
        )));
    }
    Ok(())
}
impl Archives {
    pub fn new(data_dir: &Path) -> Self {
        let data_dir = std::fs::canonicalize(data_dir).unwrap_or_else(|_| {
            if data_dir.is_absolute() {
                data_dir.to_path_buf()
            } else {
                std::env::current_dir()
                    .map(|cwd| cwd.join(data_dir))
                    .unwrap_or_else(|_| data_dir.to_path_buf())
            }
        });
        Self {
            root: data_dir.join("archives"),
            managed: data_dir.join("managed-worktrees"),
            changes: std::sync::Arc::new(tokio::sync::watch::channel(0).0),
        }
    }
    fn record_path(&self, checkout: &Path) -> PathBuf {
        self.root.join(key(checkout)).join("record.json")
    }
    pub(crate) fn retained_root(&self, record: &CheckoutArchive) -> PathBuf {
        self.root
            .join(key(&record.checkout))
            .join(&record.generation)
            .join("retained")
    }
    pub fn record(&self, checkout: &Path) -> Result<Option<CheckoutArchive>, EngineError> {
        let alias = self
            .root
            .join("aliases")
            .join(format!("{}.json", key(checkout)));
        let physical: PathBuf = match std::fs::read(alias) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|_| error("Archive checkout mapping is damaged."))?,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => canonical(checkout),
            Err(err) => return Err(err.into()),
        };
        let checkout = physical.as_path();
        let path = self.record_path(checkout);
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err.into()),
        };
        let record: CheckoutArchive = serde_json::from_slice(&bytes).map_err(|_| {
            error("Archive metadata is damaged. The checkout and checkpoints were left untouched.")
        })?;
        if !record.valid_for(checkout) {
            return Err(error("Archive metadata does not match this checkout."));
        }
        Ok(Some(record))
    }
    /// Forget recovery material only after the checkout has been removed.
    pub(crate) async fn discard(&self, repo: &Path, checkout: &Path) -> Result<(), EngineError> {
        if checkout.exists() {
            return Err(error("Remove the worktree before discarding its archive."));
        }
        let record = self.record(checkout)?;
        let physical = record
            .as_ref()
            .map(|record| record.checkout.as_path())
            .unwrap_or(checkout);
        if let Some(record) = &record {
            if std::fs::canonicalize(repo)? != std::fs::canonicalize(&record.repo)? {
                return Err(error("The archive belongs to another project."));
            }
        }
        let prefix = reference_prefix(physical);
        let refs = text(repo, &["for-each-ref", "--format=%(refname)", &prefix]).await?;
        for reference in refs.lines() {
            if !reference.starts_with(&prefix) {
                return Err(error("Unexpected archive checkpoint reference."));
            }
            text(repo, &["update-ref", "-d", reference]).await?;
        }
        let root = self.root.clone();
        let managed = self.managed.join(format!("{}.json", key(physical)));
        let physical = physical.to_path_buf();
        tokio::task::spawn_blocking(move || -> Result<(), EngineError> {
            let aliases = root.join("aliases");
            match std::fs::read_dir(&aliases) {
                Ok(entries) => {
                    for entry in entries {
                        let path = entry?.path();
                        if path.extension() == Some(OsStr::new("json"))
                            && std::fs::read(&path)
                                .ok()
                                .and_then(|bytes| serde_json::from_slice::<PathBuf>(&bytes).ok())
                                .as_ref()
                                == Some(&physical)
                        {
                            std::fs::remove_file(path)?;
                        }
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => return Err(err.into()),
            }
            for result in [
                std::fs::remove_dir_all(root.join(key(&physical))),
                std::fs::remove_file(managed),
            ] {
                if let Err(err) = result {
                    if err.kind() != std::io::ErrorKind::NotFound {
                        return Err(err.into());
                    }
                }
            }
            Ok(())
        })
        .await
        .map_err(|err| error(err.to_string()))??;
        self.notify_change();
        Ok(())
    }
    async fn save(&self, record: &CheckoutArchive) -> Result<(), EngineError> {
        let record = record.clone();
        let archives = self.clone();
        tokio::task::spawn_blocking(move || archives.save_now(&record))
            .await
            .map_err(|err| error(err.to_string()))??;
        self.notify_change();
        Ok(())
    }
    /// Startup work on archives older versions made, then the age limit, now
    /// and every few hours until `cancel`.
    pub(crate) fn start_upkeep(
        &self,
        workspace: crate::workspace_host::WorkspaceHost,
        device: String,
        sessions: crate::sessions::SessionsEngine,
        cancel: tokio_util::sync::CancellationToken,
    ) {
        let archives = self.clone();
        tokio::spawn(async move {
            let chats: Vec<_> = workspace
                .read_chats()
                .unwrap_or_default()
                .into_iter()
                .filter(|chat| chat.device_id == device)
                .collect();
            match archives
                .reconnect(&chats, &|| sessions.archive_exclusive())
                .await
            {
                Ok(0) => {}
                Ok(claimed) => tracing::info!(claimed, "archives: chats matched to their files"),
                Err(err) => tracing::debug!(error = %err, "archives: matching will retry"),
            }
            if let Err(err) = archives
                .record_unclaimed(&|| sessions.archive_exclusive())
                .await
            {
                tracing::debug!(error = %err, "archives: listing will retry");
            }
            archives.trim_old_caches();
            drop(workspace);
            loop {
                match archives
                    .clear_expired(chrono::Utc::now(), || sessions.archive_exclusive())
                    .await
                {
                    Ok(0) => {}
                    Ok(cleared) => tracing::info!(cleared, "archives: old large files cleared"),
                    Err(err) => tracing::debug!(error = %err, "archives: clearing will retry"),
                }
                tokio::select! {
                    _ = cancel.cancelled() => return,
                    _ = tokio::time::sleep(AGE_CHECK) => {}
                }
            }
        });
    }
    /// Free the caches that archives kept before new ones left them out. Runs
    /// once, in the background. Restore skips the same folders, so the two
    /// never meet.
    fn trim_old_caches(&self) {
        let archives = self.clone();
        tokio::task::spawn_blocking(move || {
            let done = archives.root.join("caches-trimmed-v1");
            if !archives.root.is_dir() || done.exists() {
                return;
            }
            match archives.trim_caches_now() {
                Ok(removed) => {
                    tracing::info!(removed, "archives: rebuildable folders removed");
                    let _ = std::fs::write(done, b"");
                }
                Err(err) => tracing::debug!(error = %err, "archives: cache trim will retry"),
            }
        });
    }
    fn trim_caches_now(&self) -> std::io::Result<usize> {
        let mut removed = 0;
        for entry in std::fs::read_dir(&self.root)? {
            let Ok(bytes) = std::fs::read(entry?.path().join("record.json")) else {
                continue;
            };
            let Ok(record) = serde_json::from_slice::<CheckoutArchive>(&bytes) else {
                continue;
            };
            if !record.valid_for(&record.checkout) {
                continue;
            }
            let archives = self
                .archives_of(&record)
                .map_err(|err| std::io::Error::other(err.to_string()))?;
            // Any other phase is an archive or a restore still under way.
            for record in archives.iter().filter(|r| r.phase == Phase::Removed) {
                removed += self.trim_archive(record)?;
            }
        }
        Ok(removed)
    }
    fn trim_archive(&self, record: &CheckoutArchive) -> std::io::Result<usize> {
        let mut removed = 0;
        {
            let retained = self.retained_root(record);
            for path in record.retained.iter().filter(|path| safe_relative(path)) {
                let saved = retained.join(path);
                if !std::fs::symlink_metadata(&saved).is_ok_and(|metadata| metadata.is_dir()) {
                    continue;
                }
                if !cache_path(path) {
                    if !app_bundle(&saved) {
                        removed += trim_caches(&saved)?;
                    }
                } else if std::fs::read_dir(&saved)?.next().is_some() && !holds_checkout(&saved) {
                    // The record names this folder, and older versions of Zuse
                    // expect to find everything it names.
                    std::fs::remove_dir_all(&saved)?;
                    std::fs::create_dir(&saved)?;
                    removed += 1;
                }
            }
        }
        Ok(removed)
    }
    pub(crate) fn notify_change(&self) {
        self.changes
            .send_modify(|revision| *revision = revision.wrapping_add(1));
    }
    pub(crate) fn watch_changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.changes.subscribe()
    }
    pub(crate) async fn remember_path(
        &self,
        path: &Path,
        physical: &Path,
    ) -> Result<(), EngineError> {
        if path == physical {
            return Ok(());
        }
        let file = self
            .root
            .join("aliases")
            .join(format!("{}.json", key(path)));
        let physical = physical.to_path_buf();
        tokio::task::spawn_blocking(move || durable_json(&file, &physical))
            .await
            .map_err(|err| error(err.to_string()))?
    }

    pub(crate) async fn register_managed(
        &self,
        repo: &Path,
        checkout: &Path,
    ) -> Result<(), EngineError> {
        let checkout = std::fs::canonicalize(checkout)?;
        let repo = std::fs::canonicalize(repo)?;
        let common_dir = PathBuf::from(
            text(
                &checkout,
                &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            )
            .await?,
        );
        let marker = ManagedCheckout {
            checkout: checkout.clone(),
            repo,
            common_dir,
        };
        let path = self.managed.join(format!("{}.json", key(&checkout)));
        tokio::task::spawn_blocking(move || durable_json(&path, &marker))
            .await
            .map_err(|err| error(err.to_string()))?
    }
    pub(crate) async fn managed_checkout(
        &self,
        repo: &Path,
        checkout: &Path,
        configured_root: &Path,
    ) -> Result<bool, EngineError> {
        let checkout = std::fs::canonicalize(checkout)?;
        let repo = std::fs::canonicalize(repo)?;
        if checkout == repo
            || !std::fs::symlink_metadata(checkout.join(".git"))
                .is_ok_and(|metadata| metadata.is_file())
        {
            return Ok(false);
        }
        let common = PathBuf::from(
            text(
                &checkout,
                &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            )
            .await?,
        );
        let expected = PathBuf::from(
            text(
                &repo,
                &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            )
            .await?,
        );
        let git_dir = PathBuf::from(text(&checkout, &["rev-parse", "--absolute-git-dir"]).await?);
        if std::fs::canonicalize(&common)? != std::fs::canonicalize(expected)?
            || std::fs::canonicalize(&git_dir)? == std::fs::canonicalize(&common)?
        {
            return Ok(false);
        }
        let marker = self.managed.join(format!("{}.json", key(&checkout)));
        if let Ok(bytes) = std::fs::read(marker) {
            let saved: ManagedCheckout = serde_json::from_slice(&bytes)
                .map_err(|_| error("Managed worktree metadata is damaged."))?;
            return Ok(saved.checkout == checkout
                && saved.repo == repo
                && saved.common_dir == common);
        }
        if std::fs::canonicalize(configured_root).is_ok_and(|root| checkout.starts_with(root)) {
            self.register_managed(&repo, &checkout).await?;
            return Ok(true);
        }
        Ok(false)
    }
    async fn snapshot_tree(&self, checkout: &Path) -> Result<String, EngineError> {
        Ok(self.snapshot_index(checkout).await?.1)
    }
    /// The checkout's files as a tree, with the temporary index that lists them.
    async fn snapshot_index(
        &self,
        checkout: &Path,
    ) -> Result<(tempfile::TempPath, String), EngineError> {
        private_dir(&self.root)?;
        let temporary = tempfile::NamedTempFile::new_in(&self.root)?.into_temp_path();
        std::fs::remove_file(&temporary)?;
        let index = Some(temporary.as_ref());
        git(
            checkout,
            &[OsStr::new("read-tree"), OsStr::new("HEAD")],
            index,
        )
        .await?;
        git(
            checkout,
            &[
                OsStr::new("add"),
                OsStr::new("-A"),
                OsStr::new("--"),
                OsStr::new("."),
            ],
            index,
        )
        .await?;
        let tree = write_tree(checkout, &temporary).await?;
        Ok((temporary, tree))
    }
    /// Bring the saved changes into a checkout that may already hold some of
    /// them, or files something else wrote since it was recreated (an editor
    /// or build tool starts as soon as the folder is back). Each path is
    /// settled on its own: only one changed both here and in the checkpoint,
    /// differently, stops the restore, before any file is touched.
    async fn apply_checkpoint(&self, record: &CheckoutArchive) -> Result<(), EngineError> {
        let checkout = &record.checkout;
        let (index, working) = self.snapshot_index(checkout).await?;
        let base = format!("{}^{{tree}}", record.head);
        let saved = format!("{}^{{tree}}", record.checkpoint);
        let merge = tempfile::NamedTempFile::new_in(&self.root)?.into_temp_path();
        std::fs::copy(&index, &merge)?;
        git(
            checkout,
            &["read-tree", "-m", "--aggressive", &base, &working, &saved].map(OsStr::new),
            Some(&merge),
        )
        .await?;
        let unmerged = git(
            checkout,
            &["diff", "--cached", "--name-only", "--diff-filter=U", "-z"].map(OsStr::new),
            Some(&merge),
        )
        .await?;
        if let Some(path) = paths(&unmerged)?.first() {
            return Err(error(format!(
                "{} has newer edits than the archived copy. Move it before retrying; the archive is retained.",
                path.display()
            )));
        }
        let merged = write_tree(checkout, &merge).await?;
        if merged != working {
            git(
                checkout,
                &["read-tree", "-m", "-u", &working, &merged].map(OsStr::new),
                Some(&index),
            )
            .await?;
        }
        Ok(())
    }
    async fn retained_paths(&self, checkout: &Path) -> Result<Vec<PathBuf>, EngineError> {
        let bytes = git(
            checkout,
            &[
                OsStr::new("ls-files"),
                OsStr::new("--others"),
                OsStr::new("--ignored"),
                OsStr::new("--exclude-standard"),
                OsStr::new("--directory"),
                OsStr::new("-z"),
            ],
            None,
        )
        .await?;
        let mut found = paths(&bytes)?
            .into_iter()
            .filter(|path| !left_out(checkout, path))
            .collect::<Vec<_>>();
        if std::fs::symlink_metadata(checkout.join(".context")).is_ok() {
            found.push(PathBuf::from(".context"));
        }
        found.sort();
        found.dedup();
        let mut roots: Vec<PathBuf> = vec![];
        for path in found {
            if !roots.iter().any(|root| path.starts_with(root)) {
                roots.push(path);
            }
        }
        Ok(roots)
    }
    pub(crate) async fn prepare(
        &self,
        repo: &Path,
        checkout: &Path,
        chats: Vec<String>,
    ) -> Result<CheckoutArchive, EngineError> {
        let checkout = std::fs::canonicalize(checkout)?;
        let repo = std::fs::canonicalize(repo)?;
        if self.root.starts_with(&checkout) || checkout.starts_with(&self.root) {
            return Err(error(
                "Archive storage must be outside the checkout being removed.",
            ));
        }
        if !text(&checkout, &["diff", "--name-only", "--diff-filter=U"])
            .await?
            .is_empty()
        {
            return Err(error(
                "Resolve merge conflicts before archiving this worktree.",
            ));
        }
        let head = text(&checkout, &["rev-parse", "HEAD"]).await?;
        let branch = text(&checkout, &["symbolic-ref", "--quiet", "--short", "HEAD"])
            .await
            .ok();
        let tree = self.snapshot_tree(&checkout).await?;
        let staged = text(&checkout, &["ls-tree", "-r", &tree]).await?;
        if staged.lines().any(|line| line.starts_with("160000 ")) {
            return Err(error(
                "Archive the nested repositories or submodules separately before removing this checkout.",
            ));
        }
        let generation = crate::new_id();
        let reference = format!("{}{generation}", reference_prefix(&checkout));
        let message = format!(
            "Zuse archive checkpoint\n\nZuse-Archive-Checkout: {}",
            key(&checkout)
        );
        let checkpoint = text(
            &checkout,
            &[
                "-c",
                "user.name=Zuse",
                "-c",
                "user.email=zuse@localhost",
                "commit-tree",
                &tree,
                "-p",
                &head,
                "-m",
                &message,
            ],
        )
        .await?;
        text(&repo, &["update-ref", &reference, &checkpoint]).await?;
        let changed = git(
            &repo,
            &[
                OsStr::new("diff"),
                OsStr::new("--name-only"),
                OsStr::new("-z"),
                OsStr::new(&head),
                OsStr::new(&checkpoint),
            ],
            None,
        )
        .await?;
        let common_dir = PathBuf::from(
            text(
                &checkout,
                &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            )
            .await?,
        );
        let retained = self.retained_paths(&checkout).await?;
        let record = CheckoutArchive {
            version: 1,
            checkout,
            repo,
            common_dir,
            head,
            branch,
            checkpoint,
            reference,
            phase: Phase::Prepared,
            changed_paths: paths(&changed)?
                .iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect(),
            generation,
            retained,
            chats,
            archived_at: Some(chrono::Utc::now()),
            cleared: false,
        };
        let saved = self.retained_root(&record);
        let source = record.checkout.clone();
        let entries = record.retained.clone();
        tokio::task::spawn_blocking(move || {
            private_dir(&saved)?;
            for path in entries {
                copy_tree(&source.join(&path), &saved.join(path), Caches::LeaveOut)?;
            }
            sync_dir(&saved)
        })
        .await
        .map_err(|err| error(err.to_string()))??;
        self.save(&record).await?;
        Ok(record)
    }
    pub(crate) async fn remove(
        &self,
        record: &mut CheckoutArchive,
    ) -> Result<ArchiveOutcome, EngineError> {
        if record.phase != Phase::Prepared {
            return Err(error("The checkout is not ready for archive cleanup."));
        }
        if text(&record.checkout, &["rev-parse", "HEAD"]).await? != record.head
            || self.snapshot_tree(&record.checkout).await?
                != text(
                    &record.repo,
                    &["rev-parse", &format!("{}^{{tree}}", record.checkpoint)],
                )
                .await?
        {
            return Err(error(
                "The checkout changed during archive. Its files were kept; retry after writes stop.",
            ));
        }
        if self.retained_paths(&record.checkout).await? != record.retained {
            return Err(error(
                "Ignored files changed during archive. Its files were kept.",
            ));
        }
        let source = record.checkout.clone();
        let saved = self.retained_root(record);
        let entries = record.retained.clone();
        tokio::task::spawn_blocking(move || {
            for path in entries {
                verify_tree(&source.join(&path), &saved.join(path), Caches::LeaveOut)?;
            }
            Ok::<_, EngineError>(())
        })
        .await
        .map_err(|err| error(err.to_string()))??;
        git(
            &record.repo,
            &[
                OsStr::new("worktree"),
                OsStr::new("remove"),
                OsStr::new("--force"),
                OsStr::new("--"),
                record.checkout.as_os_str(),
            ],
            None,
        )
        .await?;
        record.phase = Phase::Removed;
        self.save(record).await?;
        if let Err(err) = self.discard_superseded(record).await {
            tracing::debug!(error = %err, "archives: an outdated copy stays");
        }
        Ok(ArchiveOutcome::checkpoint(record, None))
    }
    async fn verify_checkout(&self, record: &CheckoutArchive) -> Result<(), EngineError> {
        if std::fs::canonicalize(&record.checkout)? != record.checkout {
            return Err(error("The restore path now points somewhere else."));
        }
        let common = PathBuf::from(
            text(
                &record.checkout,
                &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            )
            .await?,
        );
        if std::fs::canonicalize(common)? != std::fs::canonicalize(&record.common_dir)? {
            return Err(error("The restore path belongs to another repository."));
        }
        Ok(())
    }
    pub(crate) async fn restore(
        &self,
        record: &mut CheckoutArchive,
    ) -> Result<ArchiveOutcome, EngineError> {
        if std::fs::symlink_metadata(&record.checkout).is_ok() {
            match record.phase {
                Phase::Prepared | Phase::Restored => {
                    self.verify_checkout(record).await?;
                    record.phase = Phase::Restored;
                    self.save(record).await?;
                    return Ok(ArchiveOutcome::checkpoint(record, None));
                }
                Phase::Removed => {
                    return Err(error(
                        "The restore path is occupied. If another chat uses that folder, archive it first; otherwise move the folder. The archive has been kept.",
                    ));
                }
                Phase::Restoring => {
                    self.verify_checkout(record).await?;
                }
            }
        } else {
            let found = text(&record.repo, &["rev-parse", "--verify", &record.reference]).await?;
            if found != record.checkpoint {
                return Err(error(
                    "The archive checkpoint reference changed. Nothing was restored.",
                ));
            }
            let mut use_branch = if let Some(branch) = &record.branch {
                text(
                    &record.repo,
                    &["rev-parse", "--verify", &format!("refs/heads/{branch}")],
                )
                .await
                .is_ok_and(|head| head == record.head)
            } else {
                false
            };
            if use_branch {
                let occupied = format!("branch refs/heads/{}", record.branch.as_deref().unwrap());
                use_branch = !text(&record.repo, &["worktree", "list", "--porcelain"])
                    .await?
                    .lines()
                    .any(|line| line == occupied);
            }
            record.phase = Phase::Restoring;
            self.save(record).await?;
            let mut args = vec![OsStr::new("worktree"), OsStr::new("add")];
            if !use_branch {
                args.push(OsStr::new("--detach"));
            }
            args.push(OsStr::new("--"));
            args.push(record.checkout.as_os_str());
            args.push(OsStr::new(if use_branch {
                record.branch.as_deref().unwrap()
            } else {
                &record.head
            }));
            git(&record.repo, &args, None).await?;
        }
        self.verify_checkout(record).await?;
        let head = text(&record.checkout, &["rev-parse", "HEAD"]).await?;
        if head != record.head {
            return Err(error(
                "The restored checkout advanced. The checkpoint is retained; no files were overwritten.",
            ));
        }
        self.apply_checkpoint(record).await?;
        text(&record.checkout, &["reset", "--mixed", "HEAD"]).await?;
        let source = self.retained_root(record);
        let target = record.checkout.clone();
        // Archives made before caches were left out may still list some.
        let entries: Vec<_> = record
            .retained
            .iter()
            .filter(|path| !left_out(&source, path))
            .cloned()
            .collect();
        tokio::task::spawn_blocking(move || {
            for path in entries {
                copy_tree(&source.join(&path), &target.join(path), Caches::LeaveOut)?;
            }
            Ok::<_, EngineError>(())
        })
        .await
        .map_err(|err| error(err.to_string()))??;
        record.phase = Phase::Restored;
        self.save(record).await?;
        let actual_branch = text(
            &record.checkout,
            &["symbolic-ref", "--quiet", "--short", "HEAD"],
        )
        .await
        .ok();
        let mut notices = Vec::new();
        if actual_branch != record.branch {
            notices.push("The saved branch changed or is in use. Your files were restored in a detached checkout at the saved commit.");
        }
        if record.cleared {
            notices.push("Large files were cleared from this archive to free space, so they were not restored.");
        }
        let notice = (!notices.is_empty()).then(|| notices.join(" "));
        Ok(ArchiveOutcome::checkpoint(record, notice))
    }
}

impl Archives {
    /// Resolve original attachment paths without widening the live workspace jail.
    pub(crate) async fn attachment(
        &self,
        path: &Path,
    ) -> Result<Option<(PathBuf, PathBuf)>, EngineError> {
        for checkout in path.ancestors().skip(1) {
            let Some(record) = self.record(checkout)? else {
                continue;
            };
            if record.phase == Phase::Restored {
                return Ok(None);
            }
            let relative = path
                .strip_prefix(checkout)
                .map_err(|_| error("Invalid archived attachment path."))?;
            if !safe_relative(relative) {
                return Err(error("Invalid archived attachment path."));
            }
            // Any chat that used this folder may be asking; its newest archive
            // is tried first.
            let archives = self.archives_of(&record)?;
            let owner = archives
                .iter()
                .rev()
                .find(|record| self.retained_root(record).join(relative).is_file())
                .unwrap_or(&record);
            return self.saved_file(owner, relative).await.map(Some);
        }
        Ok(None)
    }
    /// One file as this archive holds it: its path, and the folder it may not
    /// leave. A file only in the checkpoint is written to a private cache.
    pub(crate) async fn saved_file(
        &self,
        record: &CheckoutArchive,
        relative: &Path,
    ) -> Result<(PathBuf, PathBuf), EngineError> {
        if !safe_relative(relative) {
            return Err(error("Invalid archived attachment path."));
        }
        let retained_root = self.retained_root(record);
        let retained = retained_root.join(relative);
        if retained.is_file() {
            let root = std::fs::canonicalize(&retained_root)?;
            let resolved = std::fs::canonicalize(&retained)?;
            if !resolved.starts_with(&root) {
                return Err(error(
                    "Archived attachment resolves outside its saved checkout.",
                ));
            }
            return Ok((resolved, root));
        }
        let cache_root = self
            .root
            .join(key(&record.checkout))
            .join(&record.generation)
            .join("materialized");
        private_dir(&cache_root)?;
        let destination = cache_root.join(relative);
        if !destination.exists() {
            if let Some(parent) = destination.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let file = tempfile::NamedTempFile::new_in(destination.parent().unwrap())?;
            let mut object = OsString::from(format!("{}:", record.checkpoint));
            #[cfg(unix)]
            object.push(relative.as_os_str());
            #[cfg(not(unix))]
            object.push(relative.to_string_lossy().replace('\\', "/"));
            let mut command = tokio::process::Command::new("git");
            command
                .current_dir(&record.repo)
                .arg("show")
                .arg(object)
                .stdin(Stdio::null())
                .stdout(Stdio::from(file.as_file().try_clone()?))
                .stderr(Stdio::piped())
                .kill_on_drop(true);
            let output = tokio::time::timeout(
                Duration::from_secs(120),
                command.spawn()?.wait_with_output(),
            )
            .await
            .map_err(|_| error("Archived attachment read timed out."))??;
            if !output.status.success() {
                return Err(error("This file is not in the saved checkout."));
            }
            file.as_file().sync_all()?;
            if let Err(err) = file.persist_noclobber(&destination) {
                if err.error.kind() != std::io::ErrorKind::AlreadyExists {
                    return Err(err.error.into());
                }
            }
        }
        let root = std::fs::canonicalize(cache_root)?;
        let resolved = std::fs::canonicalize(destination)?;
        if !resolved.starts_with(&root) {
            return Err(error("Archived attachment cache path is invalid."));
        }
        Ok((resolved, root))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Fixture {
        _temp: tempfile::TempDir,
        repo: PathBuf,
        checkout: PathBuf,
        data: PathBuf,
        archives: Archives,
        branch: String,
    }
    impl Fixture {
        async fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let repo = temp.path().join("project");
            let data = temp.path().join("data");
            let root = temp.path().join("worktrees");
            std::fs::create_dir_all(&repo).unwrap();
            text(&repo, &["init", "-b", "main"]).await.unwrap();
            std::fs::write(repo.join("tracked.txt"), "original\n").unwrap();
            std::fs::write(repo.join("deleted.txt"), "keep in HEAD\n").unwrap();
            std::fs::write(repo.join(".gitignore"), "node_modules/\n.context/\n.env\n").unwrap();
            text(&repo, &["add", "."]).await.unwrap();
            text(
                &repo,
                &[
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "user.email=fixture@localhost",
                    "commit",
                    "-m",
                    "Initial files",
                ],
            )
            .await
            .unwrap();
            let repos = crate::Repos::with_worktrees_root(&data, "host", root);
            let worktree = repos.create_worktree(&repo, "HEAD").await.unwrap();
            let checkout = PathBuf::from(&worktree.path);
            Self {
                _temp: temp,
                repo,
                checkout,
                data: data.clone(),
                archives: Archives::new(&data),
                branch: worktree.branch,
            }
        }
        fn edit(&self) {
            std::fs::write(self.checkout.join("tracked.txt"), "changed\n").unwrap();
            std::fs::remove_file(self.checkout.join("deleted.txt")).unwrap();
            std::fs::write(self.checkout.join("new.bin"), [0, 1, 255, 7]).unwrap();
            std::fs::create_dir_all(self.checkout.join(".context")).unwrap();
            std::fs::write(self.checkout.join(".context/image.png"), [137, 80, 78, 71]).unwrap();
            std::fs::write(self.checkout.join(".env"), "LOCAL_VALUE=preserved\n").unwrap();
            std::fs::create_dir_all(self.checkout.join("node_modules/cache")).unwrap();
            std::fs::write(
                self.checkout.join("node_modules/cache/rebuildable"),
                vec![42; 65536],
            )
            .unwrap();
        }
        async fn remove(&self) -> CheckoutArchive {
            let mut record = self
                .archives
                .prepare(&self.repo, &self.checkout, vec![])
                .await
                .unwrap();
            self.archives.remove(&mut record).await.unwrap();
            record
        }
    }
    #[tokio::test]
    async fn archive_roundtrip_preserves_dirty_files_context_and_index_without_moving_branch() {
        let f = Fixture::new().await;
        f.edit();
        let index = PathBuf::from(
            text(
                &f.checkout,
                &["rev-parse", "--path-format=absolute", "--git-path", "index"],
            )
            .await
            .unwrap(),
        );
        let original_index = std::fs::read(&index).unwrap();
        let head = text(&f.checkout, &["rev-parse", "HEAD"]).await.unwrap();
        let mut record = f
            .archives
            .prepare(&f.repo, &f.checkout, vec![])
            .await
            .unwrap();
        assert_eq!(std::fs::read(index).unwrap(), original_index);
        assert!(record.changed_paths.contains(&"tracked.txt".into()));
        assert!(record.changed_paths.contains(&"deleted.txt".into()));
        assert!(record.changed_paths.contains(&"new.bin".into()));
        f.archives.remove(&mut record).await.unwrap();
        assert!(!f.checkout.exists());
        assert_eq!(
            text(&f.repo, &["rev-parse", &format!("refs/heads/{}", f.branch)])
                .await
                .unwrap(),
            head
        );
        let reopened = Archives::new(&f.data);
        let mut record = reopened.record(&f.checkout).unwrap().unwrap();
        assert_eq!(record.phase, Phase::Removed);
        let (image, root) = reopened
            .attachment(&f.checkout.join(".context/image.png"))
            .await
            .unwrap()
            .unwrap();
        assert!(image.starts_with(root));
        assert_eq!(std::fs::read(image).unwrap(), [137, 80, 78, 71]);
        let (binary, _) = reopened
            .attachment(&f.checkout.join("new.bin"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(std::fs::read(binary).unwrap(), [0, 1, 255, 7]);
        reopened.restore(&mut record).await.unwrap();
        assert_eq!(
            text(&f.checkout, &["rev-parse", "HEAD"]).await.unwrap(),
            head
        );
        assert_eq!(
            std::fs::read_to_string(f.checkout.join("tracked.txt")).unwrap(),
            "changed\n"
        );
        assert!(!f.checkout.join("deleted.txt").exists());
        assert_eq!(
            std::fs::read(f.checkout.join("new.bin")).unwrap(),
            [0, 1, 255, 7]
        );
        assert_eq!(
            std::fs::read_to_string(f.checkout.join(".env")).unwrap(),
            "LOCAL_VALUE=preserved\n"
        );
        assert_eq!(
            std::fs::read(f.checkout.join(".context/image.png")).unwrap(),
            [137, 80, 78, 71]
        );
        assert!(!f.checkout.join("node_modules").exists());
        text(&f.checkout, &["diff", "--cached", "--quiet"])
            .await
            .unwrap();
        assert_eq!(
            text(&f.repo, &["rev-parse", &record.reference])
                .await
                .unwrap(),
            record.checkpoint
        );
    }
    fn chat(id: &str, branch: &str, checkout: &Path) -> zuse_protocol::Chat {
        serde_json::from_value(serde_json::json!({
            "id": id, "deviceId": "host", "archived": true, "branch": branch,
            "cwd": checkout, "createdAt": "2026-01-01T00:00:00Z",
        }))
        .unwrap()
    }
    impl Fixture {
        /// Archive what is in the folder now as `chat`'s.
        async fn archive_as(&self, chat: &str) -> CheckoutArchive {
            let mut record = self
                .archives
                .prepare(&self.repo, &self.checkout, vec![chat.into()])
                .await
                .unwrap();
            self.archives.remove(&mut record).await.unwrap();
            record
        }
        /// Another chat gets a folder of the same name, on its own branch.
        async fn reuse_folder(&self, branch: &str) {
            let path = self.checkout.to_str().unwrap();
            text(&self.repo, &["worktree", "add", "-b", branch, path, "main"])
                .await
                .unwrap();
            self.archives
                .register_managed(&self.repo, &self.checkout)
                .await
                .unwrap();
        }
        /// Two chats archived from one folder name; the first one's id is
        /// `first`, the second one's `second`.
        async fn two_chats() -> (Self, CheckoutArchive, CheckoutArchive) {
            let f = Self::new().await;
            std::fs::write(f.checkout.join("tracked.txt"), "first\n").unwrap();
            put(f.checkout.join(".context/first.md"));
            let first = f.archive_as("first").await;
            // Git dates a checkpoint in whole seconds.
            tokio::time::sleep(Duration::from_millis(1100)).await;
            f.reuse_folder("zuse/second").await;
            std::fs::write(f.checkout.join("tracked.txt"), "second\n").unwrap();
            put(f.checkout.join(".context/second.md"));
            let second = f.archive_as("second").await;
            (f, first, second)
        }
        /// What older versions left: one record, naming no chats.
        fn forget_owners(&self, first: &CheckoutArchive, second: &CheckoutArchive) {
            for record in [first, second] {
                let folder = self.archives.retained_root(record);
                std::fs::remove_file(folder.with_file_name("archive.json")).unwrap();
            }
            let mut old = second.clone();
            old.chats.clear();
            old.archived_at = None;
            durable_json(&self.archives.record_path(&old.checkout), &old).unwrap();
        }
    }
    #[tokio::test]
    async fn chats_that_used_one_folder_name_each_get_their_own_files_back() {
        let (f, _, _) = Fixture::two_chats().await;
        let first = chat("first", &f.branch, &f.checkout);
        let second = chat("second", "zuse/second", &f.checkout);
        // A file only the first chat had is still found beside the newer archive.
        let (file, _) = f
            .archives
            .attachment(&f.checkout.join(".context/first.md"))
            .await
            .unwrap()
            .unwrap();
        assert!(file.is_file());
        let mut record = f.archives.record_for(&f.checkout, &first).unwrap().unwrap();
        f.archives.restore(&mut record).await.unwrap();
        let read = || std::fs::read_to_string(f.checkout.join("tracked.txt")).unwrap();
        assert_eq!(read(), "first\n");
        assert!(f.checkout.join(".context/first.md").exists());
        assert!(!f.checkout.join(".context/second.md").exists());
        // Restoring one leaves the other's archive as it was.
        let mut other = f
            .archives
            .record_for(&f.checkout, &second)
            .unwrap()
            .unwrap();
        assert_eq!(other.phase, Phase::Removed);
        assert!(f.archives.restore(&mut other).await.is_err());
        // Archiving the first again keeps one copy of it, and frees the folder.
        let again = f.archive_as("first").await;
        assert!(!f.archives.retained_root(&record).exists());
        assert!(f.archives.retained_root(&again).exists());
        f.archives.restore(&mut other).await.unwrap();
        assert_eq!(read(), "second\n");
        let stranger = chat("stranger", "zuse/stranger", &f.checkout);
        assert!(
            f.archives
                .record_for(&f.checkout, &stranger)
                .unwrap()
                .is_none()
        );
    }
    #[tokio::test]
    async fn replaced_archives_are_matched_to_their_chats_again() {
        let (f, first, second) = Fixture::two_chats().await;
        f.forget_owners(&first, &second);
        let mut lost = chat("first", &f.branch, &f.checkout);
        let found = |chat: &zuse_protocol::Chat| {
            f.archives
                .record_for(&f.checkout, chat)
                .unwrap()
                .map(|record| record.generation)
        };
        // Never the other chat's files, matched or not.
        assert_eq!(found(&lost), None);
        // Both chats started from the same commit, so a chat still active
        // after the first archive is not its owner.
        lost.last_message_at = Some(chrono::Utc::now() + chrono::Duration::hours(1));
        assert_eq!(
            f.archives
                .reconnect(&[lost.clone()], &|| async {})
                .await
                .unwrap(),
            0
        );
        assert_eq!(found(&lost), None);
        lost.last_message_at = None;
        let newer = chat("second", "zuse/second", &f.checkout);
        let chats = [lost.clone(), newer.clone()];
        assert_eq!(f.archives.reconnect(&chats, &|| async {}).await.unwrap(), 2);
        assert_eq!(found(&lost), Some(first.generation.clone()));
        assert_eq!(found(&newer), Some(second.generation.clone()));
        assert_eq!(f.archives.reconnect(&chats, &|| async {}).await.unwrap(), 0);
        let mut record = f.archives.record_for(&f.checkout, &lost).unwrap().unwrap();
        f.archives.restore(&mut record).await.unwrap();
        assert_eq!(
            std::fs::read_to_string(f.checkout.join("tracked.txt")).unwrap(),
            "first\n"
        );
        assert!(f.checkout.join(".context/first.md").exists());
    }
    #[tokio::test]
    async fn deleting_one_chat_keeps_the_other_archives_of_its_folder() {
        let (f, first, second) = Fixture::two_chats().await;
        let gone = std::collections::HashSet::from(["second".to_owned()]);
        f.archives.discard_owned(&f.checkout, &gone).await.unwrap();
        assert!(!f.archives.retained_root(&second).exists());
        let mut kept = f
            .archives
            .record_for(&f.checkout, &chat("first", &f.branch, &f.checkout))
            .unwrap()
            .unwrap();
        assert_eq!(kept.generation, first.generation);
        f.archives.restore(&mut kept).await.unwrap();
        assert!(f.checkout.join(".context/first.md").exists());
    }
    /// Six megabytes, so it counts as large.
    fn large(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, vec![7; 6_000_000]).unwrap();
    }
    fn leave_large_files(f: &Fixture) {
        f.edit();
        let kept = f.checkout.join(".context");
        large(&kept.join("Demo.app/Contents/MacOS/Demo"));
        large(&kept.join("setup.dmg"));
        large(&kept.join("clone/.git/objects/pack/one.pack"));
        large(&kept.join("backup.git/objects/pack/one.pack"));
        std::fs::create_dir(kept.join("backup.git/refs")).unwrap();
        std::fs::write(kept.join("backup.git/HEAD"), "ref: refs/heads/main\n").unwrap();
        large(&kept.join("Holder.app/work/.git/objects/pack/one.pack"));
        large(&kept.join("notes.sqlite"));
    }
    #[tokio::test]
    async fn clearing_large_files_keeps_the_rest_and_the_chat_still_restores() {
        let f = Fixture::new().await;
        leave_large_files(&f);
        f.archive_as("one").await;
        let chats = [chat("one", &f.branch, &f.checkout)];
        let stored = f.archives.stored(&chats).unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].chat_id.as_deref(), Some("one"));
        let mut listed: Vec<_> = stored[0].items.iter().map(|i| i.path.as_str()).collect();
        listed.sort();
        assert_eq!(
            listed,
            [
                ".context/Demo.app",
                ".context/Holder.app",
                ".context/backup.git",
                ".context/clone",
                ".context/notes.sqlite",
                ".context/setup.dmg"
            ]
        );
        assert!(stored[0].bytes >= 36_000_000);

        let id = &stored[0].id;
        for outside in ["../archive.json", "/etc/hosts", ""] {
            assert!(f.archives.set_aside(id, &[outside.into()]).is_err());
        }
        assert!(f.archives.set_aside("other/one", &[]).is_err());
        f.archives
            .set_aside(
                id,
                &[".context/Demo.app".into(), ".context/setup.dmg".into()],
            )
            .unwrap();
        f.archives.empty_trash();
        assert_eq!(
            std::fs::read_dir(f.data.join("archives/trash"))
                .unwrap()
                .count(),
            0
        );
        assert_eq!(f.archives.stored(&chats).unwrap()[0].items.len(), 4);

        let mut record = f
            .archives
            .record_for(&f.checkout, &chats[0])
            .unwrap()
            .unwrap();
        let outcome = f.archives.restore(&mut record).await.unwrap();
        assert!(outcome.notice.unwrap().contains("Large files were cleared"));
        let kept = f.checkout.join(".context");
        assert!(!kept.join("Demo.app").exists() && !kept.join("setup.dmg").exists());
        assert!(kept.join("notes.sqlite").exists() && kept.join("image.png").exists());
        assert_eq!(
            std::fs::read_to_string(f.checkout.join("tracked.txt")).unwrap(),
            "changed\n"
        );
        assert!(f.checkout.join(".env").exists());
        // Its files are in the worktree again: nothing here to clear.
        assert!(f.archives.stored(&chats).unwrap().is_empty());
        assert!(
            f.archives
                .set_aside(id, &[".context/clone".into()])
                .is_err()
        );
    }
    #[tokio::test]
    async fn clearing_a_whole_kept_folder_still_restores() {
        let f = Fixture::new().await;
        // Listed by the record itself, not inside a folder it lists.
        std::fs::write(f.checkout.join(".gitignore"), "*.dmg\n").unwrap();
        large(&f.checkout.join("setup.dmg"));
        let mut record = f.archive_as("one").await;
        assert_eq!(record.retained, [PathBuf::from("setup.dmg")]);
        let id = f.archives.stored(&[]).unwrap()[0].id.clone();
        f.archives.set_aside(&id, &["setup.dmg".into()]).unwrap();
        record = f.archives.record(&record.checkout).unwrap().unwrap();
        assert!(record.retained.is_empty());
        f.archives.restore(&mut record).await.unwrap();
        assert!(f.checkout.is_dir() && !f.checkout.join("setup.dmg").exists());
    }
    #[tokio::test]
    async fn the_age_limit_is_off_until_chosen_and_leaves_what_may_be_work() {
        use zuse_protocol::storage::StorageSettings;
        let f = Fixture::new().await;
        leave_large_files(&f);
        f.archive_as("one").await;
        let later = chrono::Utc::now() + chrono::Duration::days(8);
        let clear = async |at| f.archives.clear_expired(at, || async {}).await.unwrap();
        assert_eq!(clear(later).await, 0);
        let limit = |days| StorageSettings {
            clear_archives_after_days: days,
        };
        assert!(f.archives.set_storage_settings(&limit(Some(0))).is_err());
        f.archives.set_storage_settings(&limit(Some(7))).unwrap();
        assert_eq!(f.archives.storage_settings(), limit(Some(7)));
        assert_eq!(clear(chrono::Utc::now()).await, 0);
        // A longer limit chosen while the cleanup waits for its turn counts.
        let longer = || async {
            f.archives.set_storage_settings(&limit(Some(90))).unwrap();
        };
        assert_eq!(f.archives.clear_expired(later, longer).await.unwrap(), 0);
        f.archives.set_storage_settings(&limit(Some(7))).unwrap();
        assert_eq!(clear(later).await, 1);
        assert_eq!(clear(later).await, 0);
        let left: Vec<_> = f.archives.stored(&[]).unwrap()[0]
            .items
            .iter()
            .map(|item| item.path.clone())
            .collect();
        assert_eq!(left.len(), 4);
        for kept in ["clone", "backup.git", "Holder.app", "notes.sqlite"] {
            assert!(left.contains(&format!(".context/{kept}")), "{kept}");
        }
    }
    #[tokio::test]
    async fn archives_without_a_record_are_listed_but_claim_no_chat() {
        let f = Fixture::new().await;
        leave_large_files(&f);
        let old = f.archive_as("old").await;
        // As versions before this left it: the folder's record names a newer
        // archive, and this one has none.
        let folder = f.data.join("archives").join(key(&old.checkout));
        let mut restored = f.archives.record(&old.checkout).unwrap().unwrap();
        f.archives.restore(&mut restored).await.unwrap();
        let new = f.archive_as("new").await;
        let old = folder.join(&old.generation);
        std::fs::create_dir_all(old.join("retained")).unwrap();
        large(&old.join("retained/setup.dmg"));
        text(
            &f.repo,
            &["update-ref", &restored.reference, &restored.checkpoint],
        )
        .await
        .unwrap();
        let _ = std::fs::remove_file(old.join("archive.json"));
        assert_eq!(f.archives.stored(&[]).unwrap().len(), 1);

        f.archives.record_unclaimed(&|| async {}).await.unwrap();
        let stored = f.archives.stored(&[]).unwrap();
        assert_eq!(stored.len(), 2);
        assert!(stored.iter().all(|archive| archive.archived_at.is_some()));
        let lost = chat("old", "another-branch", &f.checkout);
        assert!(f.archives.record_for(&f.checkout, &lost).unwrap().is_none());

        // Deleting the chat of the newest archive never leaves the unclaimed
        // one as the folder's answer.
        let gone = ["new".to_owned()].into();
        f.archives.discard_owned(&f.checkout, &gone).await.unwrap();
        let current = f.archives.record(&f.checkout).unwrap().unwrap();
        assert_eq!(current.generation, new.generation);
    }
    #[tokio::test]
    async fn an_archive_shared_by_two_chats_goes_with_the_last_one() {
        let (f, first, _) = Fixture::two_chats().await;
        let mut shared = first.clone();
        shared.chats.push("beside".into());
        shared.phase = Phase::Removed;
        f.archives.save_now(&shared).unwrap();
        for (id, kept) in [("first", true), ("beside", false)] {
            let gone = std::collections::HashSet::from([id.to_owned()]);
            f.archives.discard_owned(&f.checkout, &gone).await.unwrap();
            assert_eq!(f.archives.retained_root(&first).exists(), kept);
        }
    }
    #[tokio::test]
    async fn saved_files_come_from_the_asking_chats_own_archive() {
        let (f, first, second) = Fixture::two_chats().await;
        for (record, content) in [(&first, "first\n"), (&second, "second\n")] {
            let kept = f.archives.retained_root(record).join(".context/both.md");
            std::fs::write(kept, content).unwrap();
        }
        for (record, content) in [(&first, "first\n"), (&second, "second\n")] {
            for path in [".context/both.md", "tracked.txt"] {
                let (file, _) = f
                    .archives
                    .saved_file(record, Path::new(path))
                    .await
                    .unwrap();
                assert_eq!(std::fs::read_to_string(file).unwrap(), content);
            }
        }
    }
    #[test]
    fn a_marked_cache_is_left_out_but_never_an_application() {
        let temp = tempfile::tempdir().unwrap();
        for name in ["cache", "Demo.app", "notes"] {
            std::fs::create_dir(temp.path().join(name)).unwrap();
        }
        for name in ["cache", "Demo.app"] {
            std::fs::write(
                temp.path().join(name).join("CACHEDIR.TAG"),
                "Signature: 8a477f597d28d172789f06886806bc55\n",
            )
            .unwrap();
        }
        // Reading a pipe without a writer would never return.
        #[cfg(unix)]
        assert!(
            std::process::Command::new("mkfifo")
                .arg(temp.path().join("notes/CACHEDIR.TAG"))
                .status()
                .unwrap()
                .success()
        );
        assert_eq!(
            kept_entries(temp.path(), Caches::LeaveOut).unwrap(),
            ["Demo.app", "notes"]
        );
    }
    #[tokio::test]
    async fn a_new_worktree_never_takes_an_archived_chats_folder_name() {
        let f = Fixture::new().await;
        let base = f.checkout.parent().unwrap();
        for name in crate::repos::generated_worktree_names() {
            std::fs::create_dir_all(f.archives.root.join(key(&canonical(&base.join(name)))))
                .unwrap();
        }
        let repos =
            crate::Repos::with_worktrees_root(&f.data, "host", base.parent().unwrap().into());
        let worktree = repos.create_worktree(&f.repo, "HEAD").await.unwrap();
        assert_eq!(worktree.name.split('-').count(), 3, "{}", worktree.name);
    }
    fn put(path: PathBuf) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "content").unwrap();
    }
    #[tokio::test]
    async fn archives_leave_out_caches_inside_context_but_keep_work_and_applications() {
        let f = Fixture::new().await;
        let context = f.checkout.join(".context");
        put(context.join("tool/node_modules/dep/index.js"));
        put(context.join("tool/build/report.html"));
        put(context.join("Test.app/Contents/node_modules/dep/index.js"));
        put(context.join("rust/out/object.o"));
        std::fs::write(
            context.join("rust/out/CACHEDIR.TAG"),
            "Signature: 8a477f597d28d172789f06886806bc55\n",
        )
        .unwrap();
        let mut record = f.remove().await;
        f.archives.restore(&mut record).await.unwrap();
        assert!(!context.join("tool/node_modules").exists());
        assert!(!context.join("rust/out").exists());
        assert!(context.join("tool/build/report.html").exists());
        assert!(
            context
                .join("Test.app/Contents/node_modules/dep/index.js")
                .exists()
        );
    }
    /// A dependency someone works on has commits of its own.
    #[tokio::test]
    async fn a_checkout_inside_a_cache_is_archived_and_restored() {
        let f = Fixture::new().await;
        let context = f.checkout.join(".context/tool/.venv");
        let modules = f.checkout.join("node_modules");
        for folder in [&context, &modules] {
            put(folder.join("src/mine/.git/HEAD"));
            put(folder.join("src/mine/work.py"));
        }
        put(f.checkout.join(".context/other/.venv/lib.py"));
        let mut record = f.remove().await;
        assert!(!f.checkout.exists());
        assert_eq!(f.archives.trim_caches_now().unwrap(), 0);
        f.archives.restore(&mut record).await.unwrap();
        for folder in [&context, &modules] {
            assert!(folder.join("src/mine/.git/HEAD").exists());
            assert!(folder.join("src/mine/work.py").exists());
        }
        assert!(!f.checkout.join(".context/other/.venv").exists());
    }
    #[tokio::test]
    async fn trimming_old_archives_frees_caches_and_they_still_restore() {
        let f = Fixture::new().await;
        put(f.checkout.join(".context/note.md"));
        let mut record = f.remove().await;
        // What an archive made before caches were left out looks like.
        let retained = f.archives.retained_root(&record);
        put(retained.join(".context/tool/node_modules/dep/index.js"));
        put(retained.join("apps/ios/DerivedData/Build/object.o"));
        record.retained.push("apps/ios/DerivedData".into());
        f.archives.save(&record).await.unwrap();

        assert_eq!(f.archives.trim_caches_now().unwrap(), 2);
        assert!(!retained.join(".context/tool/node_modules").exists());
        assert_eq!(
            std::fs::read_dir(retained.join("apps/ios/DerivedData"))
                .unwrap()
                .count(),
            0
        );
        assert_eq!(f.archives.trim_caches_now().unwrap(), 0);
        f.archives.restore(&mut record).await.unwrap();
        assert!(f.checkout.join(".context/note.md").exists());
        assert!(!f.checkout.join("apps").exists());
    }
    #[tokio::test]
    async fn trimming_leaves_an_unfinished_archive_alone() {
        let f = Fixture::new().await;
        put(f.checkout.join(".context/note.md"));
        let record = f
            .archives
            .prepare(&f.repo, &f.checkout, vec![])
            .await
            .unwrap();
        let cache = f
            .archives
            .retained_root(&record)
            .join(".context/node_modules/index.js");
        put(cache.clone());
        assert_eq!(f.archives.trim_caches_now().unwrap(), 0);
        assert!(cache.exists());
    }
    #[tokio::test]
    async fn archive_restore_refuses_occupied_path_and_retains_checkpoint() {
        let f = Fixture::new().await;
        f.edit();
        let mut record = f.remove().await;
        std::fs::create_dir(&f.checkout).unwrap();
        std::fs::write(f.checkout.join("new-owner.txt"), "do not replace").unwrap();
        assert!(
            f.archives
                .restore(&mut record)
                .await
                .unwrap_err()
                .to_string()
                .contains("occupied")
        );
        assert_eq!(
            std::fs::read_to_string(f.checkout.join("new-owner.txt")).unwrap(),
            "do not replace"
        );
        assert_eq!(
            text(&f.repo, &["rev-parse", &record.reference])
                .await
                .unwrap(),
            record.checkpoint
        );
    }
    /// Recreate the checkout as an interrupted restore leaves it: at HEAD,
    /// with none of the saved changes applied yet.
    async fn interrupt_restore(f: &Fixture, record: &mut CheckoutArchive) {
        record.phase = Phase::Restoring;
        f.archives.save(record).await.unwrap();
        text(
            &f.repo,
            &[
                "worktree",
                "add",
                "--",
                f.checkout.to_str().unwrap(),
                &f.branch,
            ],
        )
        .await
        .unwrap();
    }
    /// A build tool that watches the folder rewrites its files the moment the
    /// checkout is back, before the saved changes are applied.
    #[tokio::test]
    async fn archive_restore_keeps_files_written_while_it_runs() {
        let f = Fixture::new().await;
        f.edit();
        std::fs::create_dir(f.checkout.join(".build")).unwrap();
        std::fs::write(f.checkout.join(".build/tag"), "cache").unwrap();
        let mut record = f.remove().await;
        interrupt_restore(&f, &mut record).await;
        std::fs::create_dir(f.checkout.join(".build")).unwrap();
        // One file the checkpoint also has, one it does not.
        std::fs::write(f.checkout.join(".build/tag"), "cache").unwrap();
        std::fs::write(f.checkout.join(".build/log"), "new").unwrap();
        f.archives.restore(&mut record).await.unwrap();
        assert_eq!(record.phase, Phase::Restored);
        let read = |path: &str| std::fs::read_to_string(f.checkout.join(path)).unwrap();
        assert_eq!(read("tracked.txt"), "changed\n");
        assert_eq!(read(".build/tag"), "cache");
        assert_eq!(read(".build/log"), "new");
        assert_eq!(read(".env"), "LOCAL_VALUE=preserved\n");
        assert!(f.checkout.join("new.bin").exists());
        assert!(!f.checkout.join("deleted.txt").exists());
        text(&f.checkout, &["diff", "--cached", "--quiet"])
            .await
            .unwrap();
    }
    #[tokio::test]
    async fn archive_restore_stops_at_a_file_changed_differently_since() {
        let f = Fixture::new().await;
        f.edit();
        let mut record = f.remove().await;
        interrupt_restore(&f, &mut record).await;
        std::fs::write(f.checkout.join("tracked.txt"), "newer\n").unwrap();
        let failure = f.archives.restore(&mut record).await.unwrap_err();
        assert!(failure.to_string().contains("tracked.txt"), "{failure}");
        assert_eq!(
            std::fs::read_to_string(f.checkout.join("tracked.txt")).unwrap(),
            "newer\n"
        );
        assert!(
            f.checkout.join("deleted.txt").exists(),
            "nothing was applied"
        );
        // Out of the way, the same archive restores.
        text(&f.checkout, &["checkout", "--", "tracked.txt"])
            .await
            .unwrap();
        f.archives.restore(&mut record).await.unwrap();
        assert_eq!(
            std::fs::read_to_string(f.checkout.join("tracked.txt")).unwrap(),
            "changed\n"
        );
    }
    #[tokio::test]
    async fn archive_restore_detaches_when_saved_branch_advanced_without_losing_dirty_files() {
        let f = Fixture::new().await;
        f.edit();
        let mut record = f.remove().await;
        std::fs::write(f.repo.join("other.txt"), "new branch work").unwrap();
        text(&f.repo, &["add", "."]).await.unwrap();
        text(
            &f.repo,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@localhost",
                "commit",
                "-m",
                "Advance repository",
            ],
        )
        .await
        .unwrap();
        let advanced = text(&f.repo, &["rev-parse", "HEAD"]).await.unwrap();
        text(
            &f.repo,
            &["update-ref", &format!("refs/heads/{}", f.branch), &advanced],
        )
        .await
        .unwrap();
        let restored = f.archives.restore(&mut record).await.unwrap();
        assert!(restored.notice.unwrap().contains("detached"));
        assert_eq!(
            text(&f.repo, &["rev-parse", &format!("refs/heads/{}", f.branch)])
                .await
                .unwrap(),
            advanced
        );
        assert_eq!(
            text(&f.checkout, &["rev-parse", "HEAD"]).await.unwrap(),
            record.head
        );
        assert_eq!(
            std::fs::read_to_string(f.checkout.join("tracked.txt")).unwrap(),
            "changed\n"
        );
    }
    #[tokio::test]
    async fn archive_journal_recovers_removal_before_phase_save_and_rejects_changed_snapshot() {
        let f = Fixture::new().await;
        f.edit();
        let mut record = f
            .archives
            .prepare(&f.repo, &f.checkout, vec![])
            .await
            .unwrap();
        std::fs::write(f.checkout.join("tracked.txt"), "newer edits").unwrap();
        assert!(f.archives.remove(&mut record).await.is_err());
        assert!(f.checkout.exists());
        let mut record = f
            .archives
            .prepare(&f.repo, &f.checkout, vec![])
            .await
            .unwrap();
        let prepared = record.clone();
        f.archives.remove(&mut record).await.unwrap();
        f.archives.save(&prepared).await.unwrap();
        let mut recovered = Archives::new(&f.data).record(&f.checkout).unwrap().unwrap();
        f.archives.restore(&mut recovered).await.unwrap();
        assert_eq!(
            std::fs::read_to_string(f.checkout.join("tracked.txt")).unwrap(),
            "newer edits"
        );
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn force_delete_rpc_removes_socket_worktree_but_preserves_shared_and_main_folders() {
        use serde_json::json;
        use zuse_rpc::{RpcService, methods};
        let f = Fixture::new().await;
        f.edit();
        let _socket = std::os::unix::net::UnixListener::bind(
            f.checkout.join(".context/appshot-activation.sock"),
        )
        .unwrap();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(&f.data).unwrap(),
            std::sync::Arc::new(crate::HarnessRegistry::new()),
            zuse_protocol::HarnessId::Mock,
            None,
        )
        .unwrap();
        core.workspace
            .create_space(
                "project",
                &core.device_id,
                &f.repo.to_string_lossy(),
                None,
                true,
            )
            .unwrap();
        let rpc = core.rpc_service();
        for (id, cwd) in [
            ("first", &f.checkout),
            ("shared", &f.checkout),
            ("main", &f.repo),
        ] {
            rpc.handle(methods::MUTATE, json!({"op":"createChat","chatId":id,"spaceId":"project","cwd":cwd,"config":{"harness":"mock","sandbox":"workspace-write"}})).await.unwrap();
        }
        assert!(
            rpc.handle(
                methods::MUTATE,
                json!({"op":"forceDeleteChat","chatId":"first","targetDeviceId":"wrong-host"})
            )
            .await
            .is_err()
        );
        rpc.handle(
            methods::MUTATE,
            json!({"op":"forceDeleteChat","chatId":"shared"}),
        )
        .await
        .unwrap();
        assert!(f.checkout.exists());
        assert!(core.workspace.chat("first").unwrap().is_some());
        assert!(core.workspace.chat("shared").unwrap().is_none());
        let error = rpc
            .handle(
                methods::MUTATE,
                json!({"op":"setChatArchived","chatId":"first","archived":true}),
            )
            .await
            .err()
            .unwrap();
        assert!(error.to_string().contains("Cannot preserve special file"));
        // Deleting a side chat keeps its parent's worktree; deleting the parent
        // also removes any remaining child conversations.
        for id in ["side", "agent"] {
            rpc.handle(methods::MUTATE, json!({"op":"createChat","chatId":id,"spaceId":"project","cwd":f.checkout,"parentChatId":"first","config":{"harness":"mock","sandbox":"workspace-write"}})).await.unwrap();
        }
        rpc.handle(
            methods::MUTATE,
            json!({"op":"forceDeleteChat","chatId":"side"}),
        )
        .await
        .unwrap();
        assert!(f.checkout.exists());
        assert!(core.workspace.chat("side").unwrap().is_none());
        rpc.handle(
            methods::MUTATE,
            json!({"op":"forceDeleteChat","chatId":"first"}),
        )
        .await
        .unwrap();
        assert!(!f.checkout.exists());
        assert!(core.workspace.chat("first").unwrap().is_none());
        assert!(core.workspace.chat("agent").unwrap().is_none());
        assert!(f.archives.record(&f.checkout).unwrap().is_none());
        rpc.handle(
            methods::MUTATE,
            json!({"op":"forceDeleteChat","chatId":"main"}),
        )
        .await
        .unwrap();
        assert!(f.repo.join("tracked.txt").exists());
        assert!(core.workspace.chat("main").unwrap().is_none());
        core.sessions.shutdown().await;
    }

    #[tokio::test]
    async fn archive_rpc_reclaims_only_after_last_shared_thread_and_restores_before_activation() {
        use serde_json::json;
        use zuse_rpc::{RpcReply, RpcService, methods};
        let f = Fixture::new().await;
        f.edit();
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(&f.data).unwrap(),
            std::sync::Arc::new(crate::HarnessRegistry::new()),
            zuse_protocol::HarnessId::Mock,
            None,
        )
        .unwrap();
        core.workspace
            .create_space(
                "project",
                &core.device_id,
                &f.repo.to_string_lossy(),
                None,
                true,
            )
            .unwrap();
        let rpc = core.rpc_service();
        let first_checkout = {
            #[cfg(unix)]
            {
                let alias = f._temp.path().join("checkout-alias");
                std::os::unix::fs::symlink(&f.checkout, &alias).unwrap();
                alias
            }
            #[cfg(not(unix))]
            {
                f.checkout.clone()
            }
        };
        for (id, cwd) in [("first", &first_checkout), ("second", &f.checkout)] {
            rpc.handle(methods::MUTATE,json!({"op":"createChat","chatId":id,"spaceId":"project","cwd":cwd,"config":{"harness":"mock","sandbox":"workspace-write"}})).await.unwrap();
        }
        let terminal = core
            .terminals
            .open_owned("first", first_checkout.to_str().unwrap(), 80, 24)
            .unwrap();
        let handle = core.doc_host.open("first").unwrap();
        handle
            .doc()
            .push_message(&zuse_doc::SessionMessageEntry {
                id: "message".into(),
                role: zuse_doc::MessageRole::Assistant,
                parts: vec![zuse_doc::MessagePart::Text {
                    id: "text".into(),
                    text: "Keep this conversation".into(),
                }],
                created_at: 0,
                device_id: core.device_id.clone(),
                status: Some(zuse_doc::MessageStatus::Complete),
                continuation_of: None,
                duration_ms: None,
            })
            .unwrap();
        assert!(rpc.handle(methods::MUTATE,json!({"op":"setChatArchived","chatId":"first","archived":true,"targetDeviceId":"wrong-host"})).await.is_err());
        assert!(!core.workspace.chat("first").unwrap().unwrap().archived);
        let RpcReply::Value(first) = rpc
            .handle(
                methods::MUTATE,
                json!({"op":"setChatArchived","chatId":"first","archived":true}),
            )
            .await
            .unwrap()
        else {
            panic!("archive must return receipt")
        };
        assert_eq!(first["archive"]["storageReclaimed"], false);
        assert!(f.checkout.exists());
        assert!(core.terminals.write_bytes(&terminal.id, b"\n").is_ok());
        use futures::StreamExt;
        let RpcReply::Stream(mut review_watch) = rpc
            .handle(methods::WATCH_CHECKOUT_DIFFS, json!({"chatId":"first"}))
            .await
            .unwrap()
        else {
            panic!("expected review stream")
        };
        review_watch.next().await.unwrap();
        let RpcReply::Value(second) = rpc
            .handle(
                methods::MUTATE,
                json!({"op":"setChatArchived","chatId":"second","archived":true}),
            )
            .await
            .unwrap()
        else {
            panic!("archive must return receipt")
        };
        assert_eq!(second["archive"]["storageReclaimed"], true);
        assert!(!f.checkout.exists());
        assert!(core.terminals.list_owned("first").is_empty());
        let RpcReply::Value(status) = rpc
            .handle(methods::GET_CHAT_ARCHIVE_STATUS, json!({"chatId":"first"}))
            .await
            .unwrap()
        else {
            panic!("archive status must be unary")
        };
        assert_eq!(status["phase"], "removed");
        assert_eq!(status["storageReclaimed"], true);
        assert!(
            status["changedPaths"]
                .as_array()
                .unwrap()
                .contains(&json!("tracked.txt"))
        );
        let RpcReply::Value(review) = rpc
            .handle(
                methods::GET_CHECKOUT_DIFF,
                json!({"chatId":"first","cwd":first_checkout,"mode":"workingTree"}),
            )
            .await
            .unwrap()
        else {
            panic!("expected saved diff")
        };
        assert!(review["patch"].as_str().unwrap().contains("+changed"));
        assert!(
            review["files"]
                .as_array()
                .unwrap()
                .iter()
                .any(|file| file["path"] == "new.bin")
        );
        let file_request = json!({"chatId":"first","cwd":review["cwd"],"checkoutId":review["checkoutId"],"path":"tracked.txt","mode":"workingTree","diffChecksum":review["checksum"]});
        let RpcReply::Value(source) = rpc
            .handle(methods::GET_CHECKOUT_FILE_DIFF_TEXT, file_request.clone())
            .await
            .unwrap()
        else {
            panic!("expected saved source")
        };
        assert_eq!(source["oldText"], "original\n");
        assert_eq!(source["newText"], "changed\n");
        let mut stale = file_request.clone();
        stale["diffChecksum"] = json!("old");
        let RpcReply::Value(source) = rpc
            .handle(methods::GET_CHECKOUT_FILE_DIFF_TEXT, stale)
            .await
            .unwrap()
        else {
            panic!("expected stale source")
        };
        assert_eq!(source["stale"], true);
        let mut outside = file_request;
        outside["path"] = json!("../outside");
        assert!(
            rpc.handle(methods::GET_CHECKOUT_FILE_DIFF_TEXT, outside)
                .await
                .is_err()
        );
        let mut mismatch = json!({"chatId":"first","cwd":f.repo,"mode":"workingTree"});
        assert!(
            rpc.handle(methods::GET_CHECKOUT_DIFF, mismatch.clone())
                .await
                .is_err()
        );
        mismatch["cwd"] = json!(first_checkout);
        mismatch["mode"] = json!("branch");
        mismatch["baseRef"] = json!("main");
        let RpcReply::Value(branch) = rpc
            .handle(methods::GET_CHECKOUT_DIFF, mismatch)
            .await
            .unwrap()
        else {
            panic!("expected branch diff")
        };
        assert!(branch["patch"].as_str().unwrap().contains("+changed"));
        let RpcReply::Value(branches) = rpc
            .handle(
                methods::LIST_BRANCHES,
                json!({"chatId":"first","repoPath":first_checkout}),
            )
            .await
            .unwrap()
        else {
            panic!("expected branches")
        };
        assert!(branches.as_array().unwrap().contains(&json!("main")));
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let frame = review_watch.next().await.unwrap();
                assert!(frame.get("error").is_none(), "{frame}");
                if frame
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|diff| diff["checksum"] == review["checksum"])
                {
                    break;
                }
            }
        })
        .await
        .expect("archive completion must wake an existing review viewer");
        assert!(
            !f.checkout.exists(),
            "review must not recreate the checkout"
        );
        // Reusing the physical path must not replace the saved source of truth.
        std::fs::create_dir(&f.checkout).unwrap();
        std::fs::write(f.checkout.join("tracked.txt"), "unrelated newer folder").unwrap();
        let RpcReply::Value(occupied) = rpc
            .handle(
                methods::GET_CHECKOUT_DIFF,
                json!({"chatId":"first","cwd":first_checkout,"mode":"workingTree"}),
            )
            .await
            .unwrap()
        else {
            panic!("expected saved diff")
        };
        assert_eq!(occupied["checksum"], review["checksum"]);
        std::fs::remove_file(f.checkout.join("tracked.txt")).unwrap();
        std::fs::remove_dir(&f.checkout).unwrap();
        // Another checkout's current HEAD must not change this saved diff.
        std::fs::write(f.repo.join("main-only.txt"), "new main work").unwrap();
        text(&f.repo, &["add", "."]).await.unwrap();
        text(
            &f.repo,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@localhost",
                "commit",
                "-m",
                "Advance main checkout",
            ],
        )
        .await
        .unwrap();
        let RpcReply::Value(stable) = rpc
            .handle(
                methods::GET_CHECKOUT_DIFF,
                json!({"chatId":"first","cwd":first_checkout,"mode":"workingTree"}),
            )
            .await
            .unwrap()
        else {
            panic!("expected stable saved diff")
        };
        assert_eq!(stable["checksum"], review["checksum"]);
        assert!(core.workspace.chat("first").unwrap().unwrap().archived);
        assert!(
            core.doc_host
                .queue_message("first", "do not revive", vec![])
                .is_err()
        );
        assert!(
            core.sessions
                .steer("first", "do not revive", None)
                .await
                .is_err()
        );
        assert_eq!(handle.doc().read_entries().unwrap().len(), 1);
        rpc.handle(
            methods::MUTATE,
            json!({"op":"setChatArchived","chatId":"first","archived":false}),
        )
        .await
        .unwrap();
        assert!(!core.workspace.chat("first").unwrap().unwrap().archived);
        assert!(core.workspace.chat("second").unwrap().unwrap().archived);
        assert_eq!(
            std::fs::read_to_string(f.checkout.join("tracked.txt")).unwrap(),
            "changed\n"
        );
        assert_eq!(handle.doc().read_entries().unwrap().len(), 1);
        core.shutdown().await;
    }

    #[tokio::test]
    async fn archive_managed_scope_excludes_main_and_external_worktrees() {
        let f = Fixture::new().await;
        let root = f._temp.path().join("worktrees");
        assert!(
            !f.archives
                .managed_checkout(&f.repo, &f.repo, &root)
                .await
                .unwrap()
        );
        assert!(
            f.archives
                .managed_checkout(&f.repo, &f.checkout, &root)
                .await
                .unwrap()
        );
        let outside = f._temp.path().join("manual");
        git(
            &f.repo,
            &[
                OsStr::new("worktree"),
                OsStr::new("add"),
                OsStr::new("--detach"),
                outside.as_os_str(),
                OsStr::new("HEAD"),
            ],
            None,
        )
        .await
        .unwrap();
        assert!(
            !f.archives
                .managed_checkout(&f.repo, &outside, &root)
                .await
                .unwrap()
        );
    }
}
