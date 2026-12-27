//! The large files archives keep, and clearing them. The chat, its code (in
//! Git) and small files such as notes and `.env` always stay.
use super::*;
use zuse_protocol::storage::{LeftoverKind, StorageSettings, StoredArchive, StoredItem};

/// Smaller files stay: they cost nothing and may be notes or settings.
const LARGE: u64 = 5 * 1000 * 1000;
const TRASH: &str = "trash";

/// Space on disk, not length: sparse and tiny files count as they cost.
fn occupied(metadata: &std::fs::Metadata) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        metadata.blocks() * 512
    }
    #[cfg(not(unix))]
    metadata.len()
}
/// Bytes under `path`. Links are not followed; what vanishes counts as nothing.
pub(crate) fn folder_size(path: &Path) -> u64 {
    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if !metadata.is_dir() {
        return occupied(&metadata);
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| match entry.file_type() {
            Ok(kind) if kind.is_dir() => folder_size(&entry.path()),
            Ok(_) => entry.metadata().map_or(0, |metadata| occupied(&metadata)),
            Err(_) => 0,
        })
        .sum()
}
/// A checkout, or a bare copy, which has Git's own files at its top.
fn is_repository(dir: &Path) -> bool {
    dir.join(".git").exists()
        || (dir.join("HEAD").is_file() && dir.join("objects").is_dir() && dir.join("refs").is_dir())
}
fn holds_repository(dir: &Path) -> bool {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .any(|entry| is_repository(&entry.path()) || holds_repository(&entry.path()))
}
fn kind_of(path: &Path, is_dir: bool) -> Option<LeftoverKind> {
    let extension = path
        .extension()
        .and_then(OsStr::to_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    match (is_dir, extension.as_str()) {
        (true, _) if is_repository(path) => Some(LeftoverKind::Repository),
        (true, "app") => Some(LeftoverKind::App),
        (true, "xcresult") => Some(LeftoverKind::TestResults),
        (true, "framework" | "xcframework" | "dsym") => Some(LeftoverKind::Framework),
        (true, _) => None,
        (false, "dmg" | "pkg" | "msi" | "exe" | "deb" | "rpm" | "appimage" | "apk" | "ipa") => {
            Some(LeftoverKind::Installer)
        }
        (false, "zip" | "gz" | "tgz" | "xz" | "zst" | "bz2" | "7z" | "tar") => {
            Some(LeftoverKind::Compressed)
        }
        // With the files SQLite keeps beside it (`app.db-wal`).
        (false, "sqlite" | "sqlite3" | "db") => Some(LeftoverKind::Database),
        (false, extension)
            if ["-wal", "-shm", "-journal"]
                .iter()
                .any(|suffix| extension.ends_with(suffix)) =>
        {
            Some(LeftoverKind::Database)
        }
        (false, _) => Some(LeftoverKind::File),
    }
}
/// Adds what is large under `dir` to `items`; returns the size of all of it.
fn collect(root: &Path, dir: &Path, items: &mut Vec<StoredItem>) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        let is_dir = entry.file_type().is_ok_and(|kind| kind.is_dir());
        let Some(kind) = kind_of(&path, is_dir) else {
            total += collect(root, &path, items);
            continue;
        };
        let bytes = folder_size(&path);
        total += bytes;
        if bytes >= LARGE
            && let Ok(relative) = path.strip_prefix(root)
            // A name that is not text could not be sent back to clear it.
            && let Some(relative) = relative.to_str()
        {
            items.push(StoredItem {
                path: relative.to_owned(),
                bytes,
                // Someone's repository inside a bundle is still theirs.
                // Databases there are part of what was built.
                kind: if is_dir && holds_repository(&path) {
                    LeftoverKind::Repository
                } else {
                    kind
                },
            });
        }
    }
    total
}

/// An archive past the age limit, and what goes from it.
struct Expired {
    id: String,
    at: chrono::DateTime<chrono::Utc>,
    paths: Vec<String>,
}
fn old_enough(
    at: chrono::DateTime<chrono::Utc>,
    now: chrono::DateTime<chrono::Utc>,
    days: u32,
) -> bool {
    now - at >= chrono::Duration::days(days.into())
}

impl Archives {
    fn settings_path(&self) -> PathBuf {
        self.root.with_file_name("storage-settings.json")
    }
    pub(crate) fn storage_settings(&self) -> StorageSettings {
        std::fs::read(self.settings_path())
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }
    pub(crate) fn set_storage_settings(
        &self,
        settings: &StorageSettings,
    ) -> Result<(), EngineError> {
        if settings.clear_archives_after_days == Some(0) {
            return Err(error("Choose at least one day."));
        }
        durable_json(&self.settings_path(), settings)
    }
    /// The newest record of every folder.
    pub(super) fn folder_records(&self) -> Result<Vec<CheckoutArchive>, EngineError> {
        let entries = match std::fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            Err(err) => return Err(err.into()),
        };
        // One damaged record must not hide the others.
        Ok(entries
            .flatten()
            .filter_map(|entry| {
                let bytes = std::fs::read(entry.path().join("record.json")).ok()?;
                let record = serde_json::from_slice::<CheckoutArchive>(&bytes).ok()?;
                (record.valid_for(&record.checkout)
                    && entry.file_name().to_str() == Some(&key(&record.checkout)))
                .then_some(record)
            })
            .collect())
    }
    /// Every archive with a record, whichever chat it belongs to.
    fn all_archives(&self) -> Result<Vec<CheckoutArchive>, EngineError> {
        let mut found = Vec::new();
        for record in self.folder_records()? {
            found.extend(self.archives_of(&record)?);
        }
        Ok(found)
    }
    fn stored_id(record: &CheckoutArchive) -> String {
        format!("{}/{}", key(&record.checkout), record.generation)
    }
    /// What each finished archive holds on disk, largest first. Blocking.
    pub(crate) fn stored(
        &self,
        chats: &[zuse_protocol::Chat],
    ) -> Result<Vec<StoredArchive>, EngineError> {
        let mut found = Vec::new();
        for record in self.all_archives()? {
            if record.phase != Phase::Removed {
                continue;
            }
            let root = self.retained_root(&record);
            let mut items = Vec::new();
            let bytes = collect(&root, &root, &mut items);
            if bytes == 0 {
                continue;
            }
            items.sort_by_key(|item| std::cmp::Reverse(item.bytes));
            let owner = chats
                .iter()
                .filter(|chat| record.chats.contains(&chat.id))
                .max_by_key(|chat| chat.is_top_level());
            let name = |path: &Path| {
                path.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            };
            found.push(StoredArchive {
                id: Self::stored_id(&record),
                chat_id: owner.map(|chat| chat.id.clone()),
                title: owner.and_then(|chat| chat.title.clone()),
                folder: name(&record.checkout),
                project: name(&record.repo),
                archived_at: record.archived_at,
                bytes,
                items,
            });
        }
        found.sort_by_key(|archive| std::cmp::Reverse(archive.bytes));
        Ok(found)
    }
    /// Take files out of a finished archive. The caller holds the archive
    /// lock, so this only moves them aside; [`Self::empty_trash`] frees them.
    /// Blocking.
    pub(crate) fn set_aside(&self, id: &str, paths: &[String]) -> Result<(), EngineError> {
        let mut record = self
            .all_archives()?
            .into_iter()
            .find(|record| Self::stored_id(record) == id)
            .filter(|record| record.phase == Phase::Removed)
            .ok_or_else(|| {
                error("This archive changed. Refresh the page before clearing its files.")
            })?;
        let root = std::fs::canonicalize(self.retained_root(&record))?;
        let trash = self.root.join(TRASH);
        private_dir(&trash)?;
        let mut sources = Vec::new();
        for path in paths.iter().map(Path::new) {
            if !safe_relative(path) {
                return Err(error("This file is outside the archive."));
            }
            let source = root.join(path);
            if std::fs::symlink_metadata(&source).is_err() {
                continue;
            }
            let parent = std::fs::canonicalize(source.parent().unwrap_or(&root))?;
            if !parent.starts_with(&root) {
                return Err(error("This file is outside the archive."));
            }
            sources.push(source);
        }
        // Restore expects everything the record names, so it stops naming
        // them before they go.
        let listed = std::mem::take(&mut record.retained);
        record.retained = listed
            .iter()
            .filter(|path| {
                let saved = root.join(path);
                !sources.iter().any(|source| saved.starts_with(source))
            })
            .cloned()
            .collect();
        record.cleared = true;
        self.save_now(&record)?;
        for source in &sources {
            if let Err(err) = std::fs::rename(source, trash.join(crate::new_id())) {
                record.retained = listed;
                record
                    .retained
                    .retain(|path| std::fs::symlink_metadata(root.join(path)).is_ok());
                self.save_now(&record)?;
                return Err(err.into());
            }
        }
        self.notify_change();
        Ok(())
    }
    /// Blocking.
    pub(crate) fn empty_trash(&self) {
        // The folder itself stays: another clearing may be moving files in.
        for entry in std::fs::read_dir(self.root.join(TRASH))
            .into_iter()
            .flatten()
            .flatten()
        {
            let path = entry.path();
            let removed = if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                std::fs::remove_dir_all(&path)
            } else {
                std::fs::remove_file(&path)
            };
            if let Err(err) = removed {
                tracing::debug!(error = %err, "archives: cleared files not freed yet");
            }
        }
    }
    /// What the age limit clears now: archive and paths. Blocking.
    fn expired(&self, now: chrono::DateTime<chrono::Utc>) -> Result<Vec<Expired>, EngineError> {
        let Some(days) = self.storage_settings().clear_archives_after_days else {
            return Ok(vec![]);
        };
        let mut found = Vec::new();
        for record in self.all_archives()? {
            // Without a date there is no age to go by.
            let Some(at) = record.archived_at.filter(|at| old_enough(*at, now, days)) else {
                continue;
            };
            if record.phase != Phase::Removed {
                continue;
            }
            let root = self.retained_root(&record);
            let mut items = Vec::new();
            collect(&root, &root, &mut items);
            let paths: Vec<_> = items
                .into_iter()
                .filter(|item| !item.kind.may_hold_work())
                .map(|item| item.path)
                .collect();
            if !paths.is_empty() {
                found.push(Expired {
                    id: Self::stored_id(&record),
                    at,
                    paths,
                });
            }
        }
        Ok(found)
    }
    /// Apply the age limit. `exclusive` keeps a restore from running while
    /// one archive's files move.
    pub(crate) async fn clear_expired<Guard, Wait>(
        &self,
        now: chrono::DateTime<chrono::Utc>,
        exclusive: impl Fn() -> Wait,
    ) -> Result<usize, EngineError>
    where
        Guard: Send + 'static,
        Wait: Future<Output = Guard>,
    {
        let archives = self.clone();
        let expired = tokio::task::spawn_blocking(move || archives.expired(now))
            .await
            .map_err(|err| error(err.to_string()))??;
        let mut cleared = 0;
        for Expired { id, at, paths } in expired {
            let guard = exclusive().await;
            let archives = self.clone();
            let moved = tokio::task::spawn_blocking(move || {
                // Held until the files are moved, also when the caller goes away.
                let _guard = guard;
                // The limit may have changed while this waited.
                archives
                    .storage_settings()
                    .clear_archives_after_days
                    .filter(|days| old_enough(at, now, *days))
                    .map(|_| archives.set_aside(&id, &paths))
            })
            .await
            .map_err(|err| error(err.to_string()))?;
            let Some(moved) = moved else {
                continue;
            };
            match moved {
                Ok(()) => cleared += 1,
                Err(err) => tracing::debug!(error = %err, "archives: large files stay"),
            }
        }
        let archives = self.clone();
        tokio::task::spawn_blocking(move || archives.empty_trash())
            .await
            .map_err(|err| error(err.to_string()))?;
        Ok(cleared)
    }
    /// Bytes in the worktrees Zuse made that are still there. Blocking.
    pub(crate) fn worktrees_size(&self) -> u64 {
        std::fs::read_dir(&self.managed)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| std::fs::read(entry.path()).ok())
            .filter_map(|bytes| serde_json::from_slice::<ManagedCheckout>(&bytes).ok())
            .map(|managed| managed.checkout)
            .collect::<std::collections::HashSet<_>>()
            .iter()
            .map(|checkout| folder_size(checkout))
            .sum()
    }
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }
}
