//! Durable intents separate migration-owned Drive items from other editors' files.
use super::*;
use std::collections::BTreeMap;

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
struct Entry {
    owned: Option<Owned>,
    pending: Option<Pending>,
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Owned {
    item: RemoteFile,
    folder: bool,
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Pending {
    command: String,
    action: Action,
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
enum Action {
    Folder,
    Write {
        content: String,
        expected: Option<RemoteFile>,
    },
    Delete {
        owned: Owned,
        files: Vec<ZapperFileVersion>,
    },
}

impl Zappers {
    fn migration_entries(&self, zapper: &str) -> Result<BTreeMap<String, Entry>> {
        let db = self
            .inner
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Zapper storage unavailable"))?;
        let mut stmt =
            db.prepare("SELECT path,state FROM zapper_file_migration_journal WHERE zapper=?1")?;
        let rows = stmt.query_map([zapper], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        rows.map(|r| {
            let (path, json) = r?;
            Ok((path, serde_json::from_str(&json)?))
        })
        .collect()
    }
    fn save_migration_entry(&self, zapper: &str, path: &str, entry: &Entry) -> Result<()> {
        self.inner.db.lock().map_err(|_| anyhow::anyhow!("Zapper storage unavailable"))?
            .execute("INSERT INTO zapper_file_migration_journal VALUES(?1,?2,?3) ON CONFLICT(zapper,path) DO UPDATE SET state=excluded.state", params![zapper,path,serde_json::to_string(entry)?])?;
        Ok(())
    }
    fn resume_migration_entry(
        &self,
        remote: &dyn RemoteFiles,
        zapper: &str,
        path: &str,
        entry: &mut Entry,
    ) -> Result<()> {
        let Some(pending) = &entry.pending else {
            return Ok(());
        };
        // A pending command is reused only until its result is durable here.
        // A later create of the same path always gets a fresh identity and ID.
        let owned = match &pending.action {
            Action::Folder => Some(Owned {
                item: RemoteFile {
                    path: path.into(),
                    item_id: Some(remote.migration_create_folder(
                        zapper,
                        &pending.command,
                        path,
                    )?),
                    version: 0,
                },
                folder: true,
            }),
            Action::Write { content, expected } => {
                let item = remote.migration_write(
                    zapper,
                    &pending.command,
                    path,
                    content,
                    expected.as_ref(),
                )?;
                ensure!(
                    item.item_id.is_some(),
                    "migration write omitted item identity"
                );
                Some(Owned {
                    item,
                    folder: false,
                })
            }
            Action::Delete { owned, files } => {
                remote.migration_delete(
                    zapper,
                    &pending.command,
                    &owned.item,
                    owned.folder,
                    files,
                )?;
                None
            }
        };
        entry.owned = owned;
        entry.pending = None;
        self.save_migration_entry(zapper, path, entry)
    }
    fn migrate_action(
        &self,
        remote: &dyn RemoteFiles,
        zapper: &str,
        path: &str,
        action: Action,
    ) -> Result<()> {
        let mut entry = self
            .migration_entries(zapper)?
            .remove(path)
            .unwrap_or_default();
        ensure!(
            entry.pending.is_none(),
            "migration intent must be recovered first"
        );
        entry.pending = Some(Pending {
            command: format!("migration-{}", uuid::Uuid::new_v4()),
            action,
        });
        self.save_migration_entry(zapper, path, &entry)?;
        self.resume_migration_entry(remote, zapper, path, &mut entry)
    }
    fn owned_migration_item(
        &self,
        zapper: &str,
        current: &RemoteFile,
        folder: bool,
    ) -> Result<Owned> {
        let owned = self
            .migration_entries(zapper)?
            .remove(&current.path)
            .and_then(|e| e.owned)
            .context("Drive conflict: this item was not created by migration")?;
        ensure!(
            owned.folder == folder && owned.item == *current,
            "Drive conflict: migration item was replaced or edited"
        );
        Ok(owned)
    }
    fn remove_migration_item(
        &self,
        remote: &dyn RemoteFiles,
        zapper: &str,
        current: RemoteFile,
        folder: bool,
    ) -> Result<()> {
        let owned = self.owned_migration_item(zapper, &current, folder)?;
        let listing = remote.list(zapper)?;
        let mut seen = vec![];
        if folder {
            for file in listing
                .files
                .iter()
                .filter(|file| file.path.starts_with(&format!("{}/", current.path)))
            {
                self.owned_migration_item(zapper, file, false)?;
                seen.push(ZapperFileVersion {
                    item_id: file.item_id.clone(),
                    path: file.path.clone(),
                    version: file.version,
                });
            }
            for path in listing
                .folders
                .iter()
                .filter(|path| path.starts_with(&format!("{}/", current.path)))
            {
                let item = folder_item(&listing, path)?;
                self.owned_migration_item(zapper, &item, true)?;
            }
        }
        self.migrate_action(
            remote,
            zapper,
            &current.path,
            Action::Delete { owned, files: seen },
        )
    }

    /// Copy each local file, preserving foreign Drive items. Every operation
    /// has a durable intent and a receipt tied to the exact resulting item.
    pub(super) fn move_files_to(&self, remote: &dyn RemoteFiles) -> Result<usize> {
        self.inner.db.lock().map_err(|_| anyhow::anyhow!("Zapper storage unavailable"))?
            .execute_batch("CREATE TABLE IF NOT EXISTS zapper_file_migration_journal(zapper TEXT NOT NULL,path TEXT NOT NULL,state TEXT NOT NULL,PRIMARY KEY(zapper,path));")?;
        let mut moved = 0;
        for zapper in self.list()? {
            for (path, mut entry) in self.migration_entries(&zapper.id)? {
                self.resume_migration_entry(remote, &zapper.id, &path, &mut entry)?;
            }
            let (local, folders) = {
                let db = self
                    .inner
                    .db
                    .lock()
                    .map_err(|_| anyhow::anyhow!("Zapper storage unavailable"))?;
                let local: BTreeMap<String,String> = files::live(&db,&zapper.id)?.into_iter()
                    .map(|(path,version)| { let content = db.query_row("SELECT content FROM zapper_files WHERE zapper=?1 AND path=?2 AND version=?3",params![zapper.id,path,version],|r|r.get(0))?; Ok((path,content)) }).collect::<Result<_>>()?;
                (local, files::folders(&db, &zapper.id)?)
            };
            if local.is_empty() && folders.is_empty() {
                continue;
            }
            let mut desired_folders = std::collections::BTreeSet::new();
            for path in folders.iter().chain(local.keys()) {
                for (end, _) in path.match_indices('/') {
                    desired_folders.insert(path[..end].to_owned());
                }
            }
            desired_folders.extend(folders);
            // Remove owned type conflicts before attempting either kind of create.
            let listing = remote.list(&zapper.id)?;
            for file in &listing.files {
                if desired_folders.contains(&file.path) {
                    self.remove_migration_item(remote, &zapper.id, file.clone(), false)?;
                }
            }
            for path in &listing.folders {
                if local.contains_key(path) {
                    self.remove_migration_item(
                        remote,
                        &zapper.id,
                        folder_item(&listing, path)?,
                        true,
                    )?;
                }
            }
            for path in &desired_folders {
                if !remote.list(&zapper.id)?.folders.contains(path) {
                    self.migrate_action(remote, &zapper.id, path, Action::Folder)?;
                }
            }
            for (path, content) in &local {
                let listing = remote.list(&zapper.id)?;
                let current = listing.files.iter().find(|f| f.path == *path).cloned();
                if let Some(file) = &current {
                    let existing = remote.read(&zapper.id, path, Some(file.version))?;
                    ensure!(
                        existing.item_id == file.item_id,
                        "Drive file changed during migration"
                    );
                    if existing.content == *content {
                        continue;
                    }
                    self.owned_migration_item(&zapper.id, file, false)?;
                }
                self.migrate_action(
                    remote,
                    &zapper.id,
                    path,
                    Action::Write {
                        content: content.clone(),
                        expected: current,
                    },
                )?;
                moved += 1;
            }
            let listing = remote.list(&zapper.id)?;
            for file in &listing.files {
                if !local.contains_key(&file.path)
                    && self.owned_migration_item(&zapper.id, file, false).is_ok()
                {
                    self.remove_migration_item(remote, &zapper.id, file.clone(), false)?;
                }
            }
            let mut obsolete: Vec<_> = listing
                .folders
                .iter()
                .filter(|p| !desired_folders.contains(*p))
                .collect();
            obsolete.sort_by_key(|p| std::cmp::Reverse(p.len()));
            for path in obsolete {
                let item = folder_item(&listing, path)?;
                // Unknown descendants belong to other editors. Keep their parent.
                if self.owned_migration_item(&zapper.id, &item, true).is_ok() {
                    let current = remote.list(&zapper.id)?;
                    if current
                        .files
                        .iter()
                        .all(|f| !f.path.starts_with(&format!("{path}/")))
                        && current
                            .folders
                            .iter()
                            .all(|p| !p.starts_with(&format!("{path}/")))
                    {
                        self.remove_migration_item(remote, &zapper.id, item, true)?;
                    }
                }
            }
            // Never discard SQLite based only on an old successful receipt.
            let final_state = remote.list(&zapper.id)?;
            ensure!(
                desired_folders
                    .iter()
                    .all(|p| final_state.folders.contains(p)),
                "migration folders missing after reconciliation"
            );
            for (path, content) in &local {
                let file = final_state
                    .files
                    .iter()
                    .find(|f| f.path == *path)
                    .context("migration file missing after reconciliation")?;
                let actual = remote.read(&zapper.id, path, Some(file.version))?;
                ensure!(
                    actual.item_id == file.item_id && actual.content == *content,
                    "migration file changed before backend switch"
                );
            }
        }
        Ok(moved)
    }
}
fn folder_item(listing: &RemoteListing, path: &str) -> Result<RemoteFile> {
    Ok(RemoteFile {
        path: path.into(),
        version: 0,
        item_id: Some(
            listing
                .folder_ids
                .get(path)
                .context("Drive folder identity missing")?
                .clone(),
        ),
    })
}
