//! A cloud Zapper's files live on its scope Drive, not on its computer's
//! disk. The cloud runtime installs a [`RemoteFiles`] client; from then on
//! every file action, list and read goes through it. Cutover keeps isolated
//! recovery rows, never live inputs for another migration. Local Zappers
//! keep their files here.
//!
//! Each change carries an id derived from the Zapper command, so retrying a
//! command whose result was lost never applies the change twice.
use super::*;

/// A server rejection that proves the migration command had no effect.
#[derive(Debug, thiserror::Error)]
#[error("Drive rejected the migration command")]
pub struct MigrationRejected;

/// A live file on the Drive: its path relative to the Zapper, and version.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RemoteFile {
    pub item_id: Option<String>,
    pub path: String,
    pub version: u32,
}

/// Every live file and folder of one Zapper.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoteListing {
    pub files: Vec<RemoteFile>,
    pub folders: Vec<String>,
    pub folder_ids: std::collections::BTreeMap<String, String>,
}

impl RemoteListing {
    pub(super) fn set_folders(self, zapper: &mut Zapper) {
        zapper.folders = self.folders;
        zapper.folder_ids = Some(self.folder_ids);
    }

    fn cache_folders(&self, db: &Connection, zapper: &str, revision: u32) -> Result<bool> {
        Ok(db.execute(
            "UPDATE zappers SET state=json_set(state,'$.folders',json(?3),'$.folderIds',json(?4))
             WHERE id=?1 AND json_extract(state,'$.revision')=?2
             AND (json_extract(state,'$.folders') IS NOT ?3 OR json_extract(state,'$.folderIds') IS NOT ?4)",
            params![zapper, revision, serde_json::to_string(&self.folders)?, serde_json::to_string(&self.folder_ids)?],
        )? != 0)
    }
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
    fn migration_write(
        &self,
        zapper: &str,
        change: &str,
        path: &str,
        content: &str,
        expected: Option<&RemoteFile>,
    ) -> Result<RemoteFile>;
    fn migration_create_folder(&self, zapper: &str, change: &str, path: &str) -> Result<String>;
    fn migration_delete(
        &self,
        zapper: &str,
        change: &str,
        item: &RemoteFile,
        folder: bool,
        files: &[ZapperFileVersion],
    ) -> Result<()>;
}

/// History reads open at most this many versions of each file.
const HISTORY_VERSIONS: usize = 10;

fn reserved(path: &str) -> bool {
    RESERVED_FILES.contains(&path)
}

mod migration;

const CUTOVER_TABLES: [&str; 4] = [
    "zapper_files",
    "zapper_file_deletions",
    "zapper_folders",
    "zapper_file_migration_journal",
];

impl Zappers {
    pub(super) fn forget_cutover_recovery(tx: &rusqlite::Transaction<'_>, id: &str) -> Result<()> {
        let exists = |name: &str| {
            tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
                [name],
                |row| row.get::<_, bool>(0),
            )
        };
        for table in CUTOVER_TABLES {
            let recovery = format!("{table}_cutover_recovery");
            if exists(&recovery)? {
                tx.execute(&format!("DELETE FROM {recovery} WHERE zapper=?1"), [id])?;
            }
        }
        if exists("zapper_file_migration_journal")? {
            tx.execute(
                "DELETE FROM zapper_file_migration_journal WHERE zapper=?1",
                [id],
            )?;
        }
        Ok(())
    }

    fn listing_gate(&self, id: &str) -> Arc<Mutex<()>> {
        let mut gates = self
            .inner
            .listing_gates
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(gate) = gates.get(id).and_then(std::sync::Weak::upgrade) {
            return gate;
        }
        gates.retain(|_, gate| gate.strong_count() > 0);
        let gate = Arc::new(Mutex::new(()));
        gates.insert(id.to_owned(), Arc::downgrade(&gate));
        gate
    }

    /// Keep this Zapper store's files on the Drive from now on: first move
    /// the files kept on this computer there, then switch. Local commands
    /// wait. Before the switch, failure leaves the live files retryable.
    /// Without a Drive fence, even successful confirmations cannot authorize
    /// discarding the original data in the recovery tables.
    ///
    /// The one command that holds the admission across Drive calls: local
    /// files must not change while they move. It runs once, at startup and
    /// off the async workers, and every wait on it is off them too: a
    /// command meanwhile waits for the move, never the runtime. Confirming
    /// the copies afterwards holds nothing.
    pub fn use_remote_files(&self, remote: Arc<dyn RemoteFiles>) -> Result<usize> {
        let admission = self.admission()?;
        if self.files_are_remote() {
            return Ok(0);
        }
        let (moved, verified) = self.move_files_to(remote.as_ref())?;
        let generation = uuid::Uuid::new_v4().to_string();
        let mut db = self
            .inner
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Zapper storage unavailable"))?;
        let tx = db.transaction()?;
        for snapshot in &verified {
            snapshot.cache_folders(&tx)?;
        }
        for table in CUTOVER_TABLES {
            if !verified.is_empty() {
                tx.execute_batch(&format!(
                    "CREATE TABLE IF NOT EXISTS {table}_cutover_recovery AS
                     SELECT '' AS generation, * FROM {table} WHERE 0;"
                ))?;
                tx.execute(
                    &format!("INSERT INTO {table}_cutover_recovery SELECT ?1, * FROM {table} WHERE zapper IN (SELECT id FROM zappers)"),
                    [&generation],
                )?;
            }
            tx.execute(&format!("DELETE FROM {table}"), [])?;
        }
        tx.commit()?;
        let _ = self.inner.remote_files.set(remote.clone());
        drop(db);
        drop(admission);
        self.inner.changed.send_modify(|n| *n = n.wrapping_add(1));
        for snapshot in verified {
            if let Err(error) = snapshot.confirm(remote.as_ref()) {
                tracing::warn!(%error, %generation, "Drive changed or unavailable at cutover; Zapper recovery rows retained");
            }
        }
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
            ("SOUL.md", ""),
            ("USER.md", ""),
            ("MEMORY.md", ""),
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
    /// A file command's change on the Drive. Returns the Zapper's folders
    /// after it; a purpose write also updates `zapper`'s purpose line.
    pub(super) fn apply_remote(
        remote: &dyn RemoteFiles,
        zapper: &mut Zapper,
        command: &ZapperCommand,
    ) -> Result<RemoteListing> {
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
        remote.list(&id)
    }

    /// The Drive's version of [`Zappers::files`]. History opens the newest
    /// [`HISTORY_VERSIONS`] versions of each file.
    pub(super) fn remote_listing_files(
        &self,
        remote: &dyn RemoteFiles,
        zapper: &Zapper,
        history: bool,
    ) -> Result<Vec<ZapperFile>> {
        let id = &zapper.id;
        let listing = {
            let gate = self.listing_gate(id);
            let _listing = gate
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let listing = remote.list(id)?;
            let db = self
                .inner
                .db
                .lock()
                .map_err(|_| anyhow::anyhow!("Zapper storage unavailable"))?;
            if listing.cache_folders(&db, id, zapper.revision)? {
                self.inner.changed.send_modify(|n| *n = n.wrapping_add(1));
            }
            listing
        };
        let mut out = vec![];
        for file in listing.files {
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
}

#[cfg(test)]
#[path = "remote_files/tests.rs"]
pub(crate) mod tests;
