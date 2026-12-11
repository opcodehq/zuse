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
}

/// History reads open at most this many versions of each file.
const HISTORY_VERSIONS: usize = 10;

fn reserved(path: &str) -> bool {
    RESERVED_FILES.contains(&path)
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
        let moved = self.move_files_to(remote.as_ref())?;
        let _ = self.inner.remote_files.set(remote);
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
            ZapperAction::MoveFolder { path, to, .. } => {
                guide(path)?;
                guide(to)?;
                remote.rename(&id, change, path, to, None)?;
            }
            ZapperAction::DeleteFolder { path, .. } => {
                guide(path)?;
                remote.delete(&id, change, path, None)?;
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
        let listing = remote.list(id)?;
        let mut own = vec![];
        let mut others = 0;
        for file in listing.files {
            if reserved(&file.path) {
                own.push(remote.read(id, &file.path, None)?);
            } else {
                others += 1;
            }
        }
        Ok((own, others))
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
            let there = remote.list(&zapper.id)?;
            for folder in &folders {
                if !there.folders.contains(folder) {
                    remote.create_folder(
                        &zapper.id,
                        &format!("move:{}:{folder}", zapper.id),
                        folder,
                    )?;
                }
            }
            for (path, content) in &local {
                if !there.files.iter().any(|f| &f.path == path) {
                    remote.write(
                        &zapper.id,
                        &format!("move:{}:{path}", zapper.id),
                        path,
                        content,
                        0,
                    )?;
                    moved += 1;
                }
            }
            let db = self
                .inner
                .db
                .lock()
                .map_err(|_| anyhow::anyhow!("Zapper storage unavailable"))?;
            for table in ["zapper_files", "zapper_file_deletions", "zapper_folders"] {
                db.execute(
                    &format!("DELETE FROM {table} WHERE zapper=?1"),
                    [&zapper.id],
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
    }
    impl MemoryDrive {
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
                self.folders
                    .lock()
                    .unwrap()
                    .retain(|(z, f)| !(z == zapper && f == path));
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
