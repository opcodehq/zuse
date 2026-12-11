//! A cloud Zapper's files live on its scope Drive, not on its computer's
//! disk. The cloud runtime installs a [`RemoteFiles`] client; from then on
//! every file action, list and read goes through it, and nothing about files
//! is kept in this engine's SQLite. Local Zappers keep their files here.
//!
//! Each change carries an id derived from the Zapper command, so retrying a
//! command whose result was lost never applies the change twice.
use super::*;

/// A live file on the Drive: its path relative to the Zapper, and version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteFile {
    pub path: String,
    pub version: u32,
}

/// Every live file and folder of one Zapper.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoteListing {
    pub files: Vec<RemoteFile>,
    pub folders: Vec<String>,
}

/// A Zapper's files on the scope Drive. Calls block until the server
/// answers; `change` ids make every change safe to retry.
pub trait RemoteFiles: Send + Sync {
    fn list(&self, zapper: &str) -> Result<RemoteListing>;
    /// One version of a file's text, the current one when `version` is None.
    fn read(&self, zapper: &str, path: &str, version: Option<u32>) -> Result<ZapperFile>;
    /// A file's versions, newest first.
    fn history(&self, zapper: &str, path: &str) -> Result<Vec<u32>>;
    /// Create a file (`expected` 0) or write its next version; returns it.
    fn write(
        &self,
        zapper: &str,
        change: &str,
        path: &str,
        content: &str,
        expected: u32,
    ) -> Result<u32>;
    /// Delete a file (naming its version) or a folder with what it holds.
    fn delete(&self, zapper: &str, change: &str, path: &str, expected: Option<u32>) -> Result<()>;
    /// Move or rename a file (naming its version) or a folder.
    fn rename(
        &self,
        zapper: &str,
        change: &str,
        path: &str,
        to: &str,
        expected: Option<u32>,
    ) -> Result<()>;
    fn create_folder(&self, zapper: &str, change: &str, path: &str) -> Result<()>;
    fn delete_folder(
        &self,
        zapper: &str,
        change: &str,
        path: &str,
        files: &[ZapperFileVersion],
    ) -> Result<()>;
    fn move_folder(
        &self,
        zapper: &str,
        change: &str,
        path: &str,
        to: &str,
        files: &[ZapperFileVersion],
    ) -> Result<()>;
    fn snapshot(&self, zapper: &str) -> Result<(Vec<ZapperFile>, usize)>;
}

/// History reads open at most this many versions of each file.
const HISTORY_VERSIONS: usize = 10;

fn reserved(path: &str) -> bool {
    RESERVED_FILES.contains(&path)
}

fn migration_id(parts: &[&str]) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    for part in parts {
        hash.update((part.len() as u64).to_le_bytes());
        hash.update(part.as_bytes());
    }
    format!("migration-{:x}", hash.finalize())
}

impl Zappers {
    /// Keep this Zapper store's files on the Drive from now on: first move
    /// the files kept on this computer there, then switch. Commands wait
    /// meanwhile, so no change lands between the copy and the switch. A
    /// failure leaves everything here and can be retried.
    pub fn use_remote_files(&self, remote: Arc<dyn RemoteFiles>) -> Result<usize> {
        let _admission = self
            .inner
            .admission
            .lock()
            .map_err(|_| anyhow::anyhow!("Zapper admission unavailable"))?;
        if self.files_are_remote() {
            return Ok(0);
        }
        let moved = self.move_files_to(remote.as_ref())?;
        let mut db = self
            .inner
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Zapper storage unavailable"))?;
        let tx = db.transaction()?;
        for table in ["zapper_files", "zapper_file_deletions", "zapper_folders"] {
            tx.execute(&format!("DELETE FROM {table}"), [])?;
        }
        tx.commit()?;
        let _ = self.inner.remote_files.set(remote);
        self.inner.changed.send_modify(|n| *n = n.wrapping_add(1));
        Ok(moved)
    }
    pub(super) fn remote_files(&self) -> Option<&Arc<dyn RemoteFiles>> {
        self.inner.remote_files.get()
    }
    /// Whether files are on the Drive, so callers can skip reading them all.
    pub fn files_are_remote(&self) -> bool {
        self.remote_files().is_some()
    }

    /// The seeded files and folders of a new Zapper, on the Drive.
    pub(super) fn seed_remote(
        remote: &dyn RemoteFiles,
        zapper: &Zapper,
        command: &str,
    ) -> Result<()> {
        for (path, content) in [
            (PURPOSE_FILE, zapper.config.purpose.as_str()),
            (files::RULES_FILE, ""),
            (files::WORKERS_FILE, ""),
            (files::NOTES_FILE, ""),
            (files::DIGEST_FILE, ""),
        ] {
            remote.write(
                &zapper.id,
                &format!("{command}:seed:{path}"),
                path,
                content,
                0,
            )?;
        }
        for folder in files::DEFAULT_FOLDERS {
            remote.create_folder(&zapper.id, &format!("{command}:seed:{folder}"), folder)?;
        }
        Ok(())
    }

    /// A file or folder action of a cloud Zapper, applied on the Drive. The
    /// rules match the local store: the Zapper's own files can be edited and
    /// restored, never moved or deleted.
    pub(super) fn apply_remote(
        remote: &dyn RemoteFiles,
        zapper: &mut Zapper,
        command: &ZapperCommand,
    ) -> Result<()> {
        let id = zapper.id.clone();
        let change = command.command_id.as_str();
        let guide = |path: &str| {
            ensure!(
                !path.starts_with(guide::GUIDE_DIR),
                "{path} is a read-only guide"
            );
            files::check_stored(path)
        };
        let fixed = |path: &str| {
            ensure!(
                !reserved(path),
                "{path} is one of the Zapper's own files: edit it, but it can't be moved, deleted or replaced"
            );
            Ok(())
        };
        match &command.action {
            ZapperAction::WriteFile {
                path,
                content,
                expected_version,
            } => {
                guide(path)?;
                ensure!(content.len() <= 1024 * 1024, "Zapper file exceeds 1 MiB");
                remote.write(&id, change, path, content, *expected_version)?;
                if path == PURPOSE_FILE {
                    zapper.config.purpose = purpose_line(content);
                }
            }
            ZapperAction::RestoreFile {
                path,
                version,
                expected_version,
            } => {
                guide(path)?;
                let old = remote.read(&id, path, Some(*version))?;
                remote.write(&id, change, path, &old.content, *expected_version)?;
                if path == PURPOSE_FILE {
                    zapper.config.purpose = purpose_line(&old.content);
                }
            }
            ZapperAction::DeleteFile {
                path,
                expected_version,
            } => {
                guide(path)?;
                fixed(path)?;
                remote.delete(&id, change, path, Some(*expected_version))?;
            }
            ZapperAction::MoveFile {
                path,
                to,
                expected_version,
            } => {
                guide(path)?;
                guide(to)?;
                fixed(path)?;
                fixed(to)?;
                remote.rename(&id, change, path, to, Some(*expected_version))?;
            }
            ZapperAction::CreateFolder { path } => {
                guide(path)?;
                remote.create_folder(&id, change, path)?;
            }
            ZapperAction::MoveFolder { path, to, files } => {
                guide(path)?;
                guide(to)?;
                fixed(path)?;
                fixed(to)?;
                remote.move_folder(&id, change, path, to, files)?;
            }
            ZapperAction::DeleteFolder { path, files } => {
                guide(path)?;
                fixed(path)?;
                remote.delete_folder(&id, change, path, files)?;
            }
            _ => bail!("not a file action"),
        }
        zapper.folders = remote.list(&id)?.folders;
        Ok(())
    }

    /// The Drive's version of [`Zappers::files`]. History opens the newest
    /// [`HISTORY_VERSIONS`] versions of each file.
    pub(super) fn remote_listing_files(
        remote: &dyn RemoteFiles,
        id: &str,
        history: bool,
    ) -> Result<Vec<ZapperFile>> {
        let mut out = vec![];
        for file in remote.list(id)?.files {
            if history {
                for version in remote
                    .history(id, &file.path)?
                    .into_iter()
                    .take(HISTORY_VERSIONS)
                {
                    out.push(remote.read(id, &file.path, Some(version))?);
                }
            } else {
                out.push(remote.read(id, &file.path, None)?);
            }
        }
        Ok(out)
    }

    /// The Drive's version of [`Zappers::turn_files`]: the Zapper's own files
    /// with their text, and how many other files there are.
    pub(super) fn remote_turn_files(
        remote: &dyn RemoteFiles,
        id: &str,
    ) -> Result<(Vec<ZapperFile>, usize)> {
        remote.snapshot(id)
    }

    /// Move the files kept on this computer to the Drive: the current
    /// version of each live file and every folder, then forget them here.
    /// Older versions are not carried over; the Drive starts at version 1.
    fn move_files_to(&self, remote: &dyn RemoteFiles) -> Result<usize> {
        let mut moved = 0;
        for zapper in self.list()? {
            let (local, folders) = {
                let db = self
                    .inner
                    .db
                    .lock()
                    .map_err(|_| anyhow::anyhow!("Zapper storage unavailable"))?;
                let mut stmt = db.prepare("SELECT f.path,f.content FROM zapper_files f WHERE f.zapper=?1 AND f.version=(SELECT MAX(version) FROM zapper_files WHERE zapper=f.zapper AND path=f.path) AND NOT EXISTS(SELECT 1 FROM zapper_file_deletions d WHERE d.zapper=f.zapper AND d.path=f.path AND d.version=f.version)")?;
                let local: Vec<(String, String)> = stmt
                    .query_map([&zapper.id], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<rusqlite::Result<_>>()?;
                (local, files::folders(&db, &zapper.id)?)
            };
            if local.is_empty() && folders.is_empty() {
                continue;
            }
            // Local files and explicit folders can have implicit parents.
            // Keep their full ancestry when reconciling a partial Drive copy.
            let mut desired_folders = std::collections::BTreeSet::new();
            for path in folders.iter().chain(local.iter().map(|(path, _)| path)) {
                for (end, _) in path.match_indices('/') {
                    desired_folders.insert(path[..end].to_owned());
                }
            }
            desired_folders.extend(folders);
            let folders: Vec<_> = desired_folders.into_iter().collect();
            let there = remote.list(&zapper.id)?;
            for folder in &folders {
                if !there.folders.contains(folder) {
                    remote.create_folder(
                        &zapper.id,
                        &migration_id(&[&zapper.id, "folder", folder]),
                        folder,
                    )?;
                }
            }
            for (path, content) in &local {
                let current = there.files.iter().find(|f| &f.path == path);
                if let Some(file) = current {
                    if remote.read(&zapper.id, path, Some(file.version))?.content == *content {
                        continue;
                    }
                }
                let expected = current.map_or(0, |f| f.version);
                remote.write(
                    &zapper.id,
                    &migration_id(&[&zapper.id, "file", path, content, &expected.to_string()]),
                    path,
                    content,
                    expected,
                )?;
                moved += 1;
            }
            // Local state remains authoritative until every Zapper is copied.
            // Remove partial copies whose local file was deleted during a retry gap.
            for file in &there.files {
                if !local.iter().any(|(path, _)| path == &file.path) {
                    remote.delete(
                        &zapper.id,
                        &migration_id(&[
                            &zapper.id,
                            "delete",
                            &file.path,
                            &file.version.to_string(),
                        ]),
                        &file.path,
                        Some(file.version),
                    )?;
                }
            }
            let mut removed_folders: Vec<_> = there
                .folders
                .iter()
                .filter(|folder| !folders.contains(folder))
                .collect();
            removed_folders.sort_by_key(|folder| std::cmp::Reverse(folder.len()));
            for folder in removed_folders {
                let current = remote.list(&zapper.id)?;
                let seen: Vec<_> = current
                    .files
                    .iter()
                    .filter(|file| file.path.starts_with(&format!("{folder}/")))
                    .map(|file| ZapperFileVersion {
                        path: file.path.clone(),
                        version: file.version,
                    })
                    .collect();
                remote.delete_folder(
                    &zapper.id,
                    &migration_id(&[&zapper.id, "delete-folder", folder]),
                    folder,
                    &seen,
                )?;
            }
        }
        Ok(moved)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::zappers::tests::{command, create};
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    /// The Drive, in memory: path → versions, plus applied change ids.
    #[derive(Default)]
    pub(crate) struct MemoryDrive {
        files: Mutex<BTreeMap<(String, String), Vec<String>>>,
        folders: Mutex<Vec<(String, String)>>,
        changes: Mutex<Vec<String>>,
        fail_zapper: Mutex<Option<String>>,
    }
    impl MemoryDrive {
        fn check_folder(&self, zapper: &str, path: &str, seen: &[ZapperFileVersion]) -> Result<()> {
            let listing = self.list(zapper)?;
            ensure!(listing.folders.iter().any(|f| f == path), "not a folder");
            let current: BTreeMap<_, _> = listing
                .files
                .into_iter()
                .filter(|f| f.path.starts_with(&format!("{path}/")))
                .map(|f| (f.path, f.version))
                .collect();
            let seen: BTreeMap<_, _> = seen.iter().map(|f| (f.path.clone(), f.version)).collect();
            ensure!(current == seen, "folder changed");
            Ok(())
        }
        fn once(&self, change: &str) -> bool {
            let mut changes = self.changes.lock().unwrap();
            if changes.iter().any(|c| c == change) {
                return false;
            }
            changes.push(change.into());
            true
        }
    }
    impl RemoteFiles for MemoryDrive {
        fn snapshot(&self, zapper: &str) -> Result<(Vec<ZapperFile>, usize)> {
            let listing = self.list(zapper)?;
            let others = listing.files.iter().filter(|f| !reserved(&f.path)).count();
            let own = listing
                .files
                .into_iter()
                .filter(|f| reserved(&f.path))
                .map(|f| self.read(zapper, &f.path, Some(f.version)))
                .collect::<Result<_>>()?;
            Ok((own, others))
        }
        fn delete_folder(
            &self,
            zapper: &str,
            change: &str,
            path: &str,
            seen: &[ZapperFileVersion],
        ) -> Result<()> {
            self.check_folder(zapper, path, seen)?;
            self.delete(zapper, change, path, None)
        }
        fn move_folder(
            &self,
            zapper: &str,
            change: &str,
            path: &str,
            to: &str,
            seen: &[ZapperFileVersion],
        ) -> Result<()> {
            self.check_folder(zapper, path, seen)?;
            self.rename(zapper, change, path, to, None)
        }
        fn list(&self, zapper: &str) -> Result<RemoteListing> {
            let files = self.files.lock().unwrap();
            let mut folders: Vec<String> = self
                .folders
                .lock()
                .unwrap()
                .iter()
                .filter(|(z, _)| z == zapper)
                .map(|(_, f)| f.clone())
                .collect();
            folders.sort();
            Ok(RemoteListing {
                files: files
                    .iter()
                    .filter(|((z, _), _)| z == zapper)
                    .map(|((_, path), versions)| RemoteFile {
                        path: path.clone(),
                        version: versions.len() as u32,
                    })
                    .collect(),
                folders,
            })
        }
        fn read(&self, zapper: &str, path: &str, version: Option<u32>) -> Result<ZapperFile> {
            let files = self.files.lock().unwrap();
            let versions = files
                .get(&(zapper.into(), path.into()))
                .context("no such file")?;
            let version = version.unwrap_or(versions.len() as u32);
            Ok(ZapperFile {
                path: path.into(),
                version,
                content: versions
                    .get(version as usize - 1)
                    .context("no such version")?
                    .clone(),
                deleted: false,
            })
        }
        fn history(&self, zapper: &str, path: &str) -> Result<Vec<u32>> {
            let len = self.files.lock().unwrap()[&(zapper.into(), path.into())].len() as u32;
            Ok((1..=len).rev().collect())
        }
        fn write(
            &self,
            zapper: &str,
            change: &str,
            path: &str,
            content: &str,
            expected: u32,
        ) -> Result<u32> {
            ensure!(
                self.fail_zapper.lock().unwrap().as_deref() != Some(zapper),
                "injected upload failure"
            );
            let mut files = self.files.lock().unwrap();
            let versions = files.entry((zapper.into(), path.into())).or_default();
            if !self.once(change) {
                return Ok(versions.len() as u32);
            }
            ensure!(versions.len() as u32 == expected, "version conflict");
            versions.push(content.into());
            Ok(versions.len() as u32)
        }
        fn delete(
            &self,
            zapper: &str,
            change: &str,
            path: &str,
            _expected: Option<u32>,
        ) -> Result<()> {
            if self.once(change) {
                self.files.lock().unwrap().retain(|(z, p), _| {
                    !(z == zapper && (p == path || p.starts_with(&format!("{path}/"))))
                });
                self.folders.lock().unwrap().retain(|(z, f)| {
                    !(z == zapper && (f == path || f.starts_with(&format!("{path}/"))))
                });
            }
            Ok(())
        }
        fn rename(
            &self,
            zapper: &str,
            change: &str,
            path: &str,
            to: &str,
            _expected: Option<u32>,
        ) -> Result<()> {
            if self.once(change) {
                let mut files = self.files.lock().unwrap();
                let versions = files
                    .remove(&(zapper.into(), path.into()))
                    .context("no such file")?;
                files.insert((zapper.into(), to.into()), versions);
            }
            Ok(())
        }
        fn create_folder(&self, zapper: &str, change: &str, path: &str) -> Result<()> {
            if self.once(change) {
                self.folders
                    .lock()
                    .unwrap()
                    .push((zapper.into(), path.into()));
            }
            Ok(())
        }
    }

    fn local_rows(store: &Zappers) -> i64 {
        store
            .inner
            .db
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM zapper_files", [], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn cloud_zapper_files_live_on_the_drive_and_none_on_this_computer() {
        let dir = tempfile::tempdir().unwrap();
        let store = Zappers::open(dir.path(), "local").unwrap();
        let drive = Arc::new(MemoryDrive::default());
        store.use_remote_files(drive.clone()).unwrap();
        create(&store, "release");
        assert_eq!(local_rows(&store), 0);
        let notes = store.file("release", files::NOTES_FILE).unwrap();
        assert_eq!((notes.version, notes.content.as_str()), (1, ""));
        let write = command(
            "release",
            "notes",
            ZapperAction::WriteFile {
                path: files::NOTES_FILE.into(),
                content: "ship friday".into(),
                expected_version: 1,
            },
        );
        store.command(write.clone()).unwrap();
        // A retried command doesn't write a third version.
        store.command(write).unwrap();
        assert_eq!(store.file("release", files::NOTES_FILE).unwrap().version, 2);
        store
            .command(command(
                "release",
                "report",
                ZapperAction::WriteFile {
                    path: "reports/day-1.md".into(),
                    content: "green".into(),
                    expected_version: 0,
                },
            ))
            .unwrap();
        let (own, others) = store.turn_files("release").unwrap();
        assert_eq!(own.len(), 5);
        assert_eq!(others, 1);
        assert!(own.iter().any(|f| f.content == "ship friday"));
        // The Zapper's own files can't be deleted; history opens old versions.
        assert!(
            store
                .command(command(
                    "release",
                    "drop-notes",
                    ZapperAction::DeleteFile {
                        path: files::NOTES_FILE.into(),
                        expected_version: 2,
                    },
                ))
                .is_err()
        );
        let history = store.files("release", true).unwrap();
        assert!(
            history
                .iter()
                .any(|f| f.path == files::NOTES_FILE && f.version == 1)
        );
        assert_eq!(
            store.get("release").unwrap().folders,
            ["handoffs", "reports"]
        );
        assert_eq!(local_rows(&store), 0);
    }

    #[test]
    fn migration_ids_are_bounded_and_track_updated_content() {
        let path = format!("reports/{}.md", "x".repeat(242));
        assert!(migration_id(&[&"z".repeat(160), &path, "content"]).len() <= 256);
        assert_ne!(
            migration_id(&["file", &path, "old"]),
            migration_id(&["file", &path, "new"])
        );
    }

    #[test]
    fn failed_migration_preserves_all_local_files_and_reconciles_retry_changes() {
        let dir = tempfile::tempdir().unwrap();
        let store = Zappers::open(dir.path(), "local").unwrap();
        create(&store, "first");
        create(&store, "second");
        let ids: Vec<_> = store.list().unwrap().into_iter().map(|z| z.id).collect();
        let first = &ids[0];
        let second = &ids[1];
        store
            .command(command(
                first,
                "implicit-parents",
                ZapperAction::WriteFile {
                    path: "custom/nested/keep.md".into(),
                    content: "keep through retry".into(),
                    expected_version: 0,
                },
            ))
            .unwrap();
        store
            .command(command(
                first,
                "nested-empty-folder",
                ZapperAction::CreateFolder {
                    path: "implicit-parent/empty".into(),
                },
            ))
            .unwrap();
        store
            .command(command(
                first,
                "draft",
                ZapperAction::WriteFile {
                    path: "reports/draft.md".into(),
                    content: "draft".into(),
                    expected_version: 0,
                },
            ))
            .unwrap();
        let before = local_rows(&store);
        let drive = Arc::new(MemoryDrive::default());
        *drive.fail_zapper.lock().unwrap() = Some(second.clone());
        assert!(store.use_remote_files(drive.clone()).is_err());
        assert_eq!(local_rows(&store), before);
        assert!(!store.files_are_remote());
        assert_eq!(
            store.file(first, "reports/draft.md").unwrap().content,
            "draft"
        );
        store
            .command(command(
                first,
                "update",
                ZapperAction::WriteFile {
                    path: files::NOTES_FILE.into(),
                    content: "new notes".into(),
                    expected_version: 1,
                },
            ))
            .unwrap();
        store
            .command(command(
                first,
                "remove",
                ZapperAction::DeleteFile {
                    path: "reports/draft.md".into(),
                    expected_version: 1,
                },
            ))
            .unwrap();
        *drive.fail_zapper.lock().unwrap() = None;
        let changes = store.watch();
        store.use_remote_files(drive.clone()).unwrap();
        assert!(changes.has_changed().unwrap());
        assert_eq!(local_rows(&store), 0);
        assert_eq!(
            store.file(first, files::NOTES_FILE).unwrap().content,
            "new notes"
        );
        assert!(store.file(first, "reports/draft.md").is_err());
        assert_eq!(
            store.file(first, "custom/nested/keep.md").unwrap().content,
            "keep through retry"
        );
        let listing = drive.list(first).unwrap();
        for folder in [
            "custom",
            "custom/nested",
            "implicit-parent",
            "implicit-parent/empty",
        ] {
            assert!(listing.folders.iter().any(|path| path == folder));
        }
        assert!(
            drive
                .changes
                .lock()
                .unwrap()
                .iter()
                .all(|id| id.len() <= 256)
        );
    }

    #[test]
    fn folder_mutations_reject_reserved_files_and_stale_snapshots() {
        let dir = tempfile::tempdir().unwrap();
        let store = Zappers::open(dir.path(), "local").unwrap();
        store
            .use_remote_files(Arc::new(MemoryDrive::default()))
            .unwrap();
        create(&store, "release");
        for action in [
            ZapperAction::DeleteFolder {
                path: files::RULES_FILE.into(),
                files: vec![],
            },
            ZapperAction::MoveFolder {
                path: files::RULES_FILE.into(),
                to: "moved".into(),
                files: vec![],
            },
        ] {
            assert!(
                store
                    .command(command("release", "reserved-folder", action))
                    .is_err()
            );
        }
        store
            .command(command(
                "release",
                "report",
                ZapperAction::WriteFile {
                    path: "reports/a.md".into(),
                    content: "new".into(),
                    expected_version: 0,
                },
            ))
            .unwrap();
        assert!(
            store
                .command(command(
                    "release",
                    "stale",
                    ZapperAction::DeleteFolder {
                        path: "reports".into(),
                        files: vec![]
                    }
                ))
                .is_err()
        );
        assert!(store.file("release", "reports/a.md").is_ok());
    }

    #[test]
    fn files_kept_on_this_computer_move_to_the_drive_once() {
        let dir = tempfile::tempdir().unwrap();
        let store = Zappers::open(dir.path(), "local").unwrap();
        create(&store, "release");
        store
            .command(command(
                "release",
                "notes",
                ZapperAction::WriteFile {
                    path: files::NOTES_FILE.into(),
                    content: "plan".into(),
                    expected_version: 1,
                },
            ))
            .unwrap();
        assert!(local_rows(&store) > 0);
        let drive = Arc::new(MemoryDrive::default());
        assert_eq!(store.use_remote_files(drive.clone()).unwrap(), 5);
        assert_eq!(local_rows(&store), 0);
        assert_eq!(
            store.file("release", files::NOTES_FILE).unwrap().content,
            "plan"
        );
        assert_eq!(
            drive.list("release").unwrap().folders,
            ["handoffs", "reports"]
        );
        // Moving again finds nothing left on this computer.
        assert_eq!(store.move_files_to(drive.as_ref()).unwrap(), 0);
    }
}
