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
        files: Vec<InternFileVersion>,
    },
}

struct Migration<'a> {
    store: &'a Interns,
    remote: &'a dyn RemoteFiles,
    intern: &'a str,
    journal: BTreeMap<String, Entry>,
    items: BTreeMap<String, Owned>,
}

fn index(listing: RemoteListing) -> Result<BTreeMap<String, Owned>> {
    let mut items = BTreeMap::new();
    for path in &listing.folders {
        let item = folder_item(&listing, path)?;
        items.insert(path.clone(), Owned { item, folder: true });
    }
    for item in listing.files {
        ensure!(item.item_id.is_some(), "Drive file identity missing");
        ensure!(
            items
                .insert(
                    item.path.clone(),
                    Owned {
                        item,
                        folder: false
                    }
                )
                .is_none(),
            "duplicate Drive path"
        );
    }
    Ok(items)
}

impl Migration<'_> {
    fn apply(&mut self, path: &str, action: Action) -> Result<()> {
        let entry = self.journal.entry(path.into()).or_default();
        ensure!(
            entry.pending.is_none(),
            "migration intent must be recovered first"
        );
        entry.pending = Some(Pending {
            command: format!("migration-{}", uuid::Uuid::new_v4()),
            action,
        });
        self.store.save_migration_entry(self.intern, path, entry)?;
        self.store
            .resume_migration_entry(self.remote, self.intern, path, entry)?;
        if let Some(owned) = &entry.owned {
            self.items.insert(path.into(), owned.clone());
        } else if self
            .items
            .remove(path)
            .is_some_and(|removed| removed.folder)
        {
            let descendants: Vec<_> = self
                .descendants(path)
                .map(|item| item.item.path.clone())
                .collect();
            for child in descendants {
                self.items.remove(&child);
            }
        }
        Ok(())
    }

    fn descendants(&self, path: &str) -> impl Iterator<Item = &Owned> {
        let prefix = format!("{path}/");
        self.items
            .range(prefix.clone()..)
            .take_while(move |(path, _)| path.starts_with(&prefix))
            .map(|(_, item)| item)
    }

    fn owned(&self, current: &Owned) -> bool {
        self.journal
            .get(&current.item.path)
            .and_then(|entry| entry.owned.as_ref())
            .is_some_and(|owned| owned.folder == current.folder && owned.item == current.item)
    }

    fn remove(&mut self, path: &str) -> Result<()> {
        let owned = self.items[path].clone();
        ensure!(
            self.owned(&owned),
            "Drive conflict: migration item was replaced, edited or created by another editor"
        );
        let mut files = vec![];
        if owned.folder {
            for child in self.descendants(path) {
                ensure!(
                    self.owned(child),
                    "Drive conflict: folder contains an unowned item"
                );
                files.push(InternFileVersion {
                    item_id: child.item.item_id.clone(),
                    path: child.item.path.clone(),
                    version: child.item.version,
                });
            }
        }
        self.apply(path, Action::Delete { owned, files })
    }

    fn reconcile(
        &mut self,
        local: &BTreeMap<String, String>,
        folders: &std::collections::BTreeSet<String>,
        moved: &mut usize,
    ) -> Result<()> {
        self.items = index(self.remote.list(self.intern)?)?;
        for path in folders {
            if self.items.get(path).is_some_and(|item| !item.folder) {
                self.remove(path)?;
            }
        }
        for path in local.keys() {
            if self.items.get(path).is_some_and(|item| item.folder) {
                self.remove(path)?;
            }
        }
        for path in folders {
            if !self.items.contains_key(path) {
                self.apply(path, Action::Folder)?;
            }
        }
        for (path, content) in local {
            let current = self.items.get(path);
            if let Some(file) = current {
                let existing = self.remote.read(self.intern, path, None)?;
                ensure!(
                    existing.item_id == file.item.item_id && existing.version == file.item.version,
                    "Drive file changed during migration"
                );
                if existing.content == *content {
                    continue;
                }
                ensure!(
                    self.owned(file),
                    "Drive conflict: migration file was replaced, edited or created by another editor"
                );
            }
            self.apply(
                path,
                Action::Write {
                    content: content.clone(),
                    expected: current.map(|file| file.item.clone()),
                },
            )?;
            *moved += 1;
        }
        let obsolete: Vec<_> = self
            .items
            .iter()
            .rev()
            .filter(|(path, item)| {
                !local.contains_key(*path) && !folders.contains(*path) && self.owned(item)
            })
            .map(|(path, _)| path.clone())
            .collect();
        for path in obsolete {
            if self.descendants(&path).next().is_none() {
                self.remove(&path)?;
            }
        }
        Ok(())
    }
}
pub(super) struct Verified {
    intern: String,
    revision: u32,
    folders: RemoteListing,
    items: Vec<Owned>,
}

impl Verified {
    pub(super) fn cache_folders(&self, db: &Connection) -> Result<()> {
        self.folders
            .cache_folders(db, &self.intern, self.revision)?;
        Ok(())
    }

    pub(super) fn confirm(self, remote: &dyn RemoteFiles) -> Result<()> {
        let current = index(remote.list(&self.intern)?)?;
        for expected in self.items {
            ensure!(
                current.get(&expected.item.path).is_some_and(
                    |item| item.folder == expected.folder && item.item == expected.item
                ),
                "Drive changed during Intern cutover"
            );
        }
        Ok(())
    }
}

impl Interns {
    fn migration_entries(&self, intern: &str) -> Result<BTreeMap<String, Entry>> {
        let db = self
            .inner
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Intern storage unavailable"))?;
        let mut stmt =
            db.prepare("SELECT path,state FROM intern_file_migration_journal WHERE intern=?1")?;
        let rows = stmt.query_map([intern], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        rows.map(|r| {
            let (path, json) = r?;
            Ok((path, serde_json::from_str(&json)?))
        })
        .collect()
    }
    fn save_migration_entry(&self, intern: &str, path: &str, entry: &Entry) -> Result<()> {
        self.inner.db.lock().map_err(|_| anyhow::anyhow!("Intern storage unavailable"))?
            .execute("INSERT INTO intern_file_migration_journal VALUES(?1,?2,?3) ON CONFLICT(intern,path) DO UPDATE SET state=excluded.state", params![intern,path,serde_json::to_string(entry)?])?;
        Ok(())
    }
    fn resume_migration_entry(
        &self,
        remote: &dyn RemoteFiles,
        intern: &str,
        path: &str,
        entry: &mut Entry,
    ) -> Result<()> {
        let Some(pending) = &entry.pending else {
            return Ok(());
        };
        // A pending command is reused only until its result is durable here.
        // A later create of the same path always gets a fresh identity and ID.
        let result = (|| -> Result<Option<Owned>> {
            Ok(match &pending.action {
                Action::Folder => Some(Owned {
                    item: RemoteFile {
                        path: path.into(),
                        item_id: Some(remote.migration_create_folder(
                            intern,
                            &pending.command,
                            path,
                        )?),
                        version: 0,
                    },
                    folder: true,
                }),
                Action::Write { content, expected } => {
                    let item = remote.migration_write(
                        intern,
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
                        intern,
                        &pending.command,
                        &owned.item,
                        owned.folder,
                        files,
                    )?;
                    None
                }
            })
        })();
        match result {
            Ok(owned) => entry.owned = owned,
            Err(error) if error.is::<MigrationRejected>() => {
                entry.pending = None;
                self.save_migration_entry(intern, path, entry)?;
                return Err(error);
            }
            Err(error) => return Err(error),
        }
        entry.pending = None;
        self.save_migration_entry(intern, path, entry)
    }
    /// Copy each local file, preserving foreign Drive items. Every operation
    /// has a durable intent and a receipt tied to the exact resulting item.
    pub(super) fn move_files_to(&self, remote: &dyn RemoteFiles) -> Result<(usize, Vec<Verified>)> {
        self.inner.db.lock().map_err(|_| anyhow::anyhow!("Intern storage unavailable"))?
            .execute_batch("CREATE TABLE IF NOT EXISTS intern_file_migration_journal(intern TEXT NOT NULL,path TEXT NOT NULL,state TEXT NOT NULL,PRIMARY KEY(intern,path));")?;
        let mut moved = 0;
        let mut verified = Vec::new();
        for intern in self.list()? {
            let mut journal = self.migration_entries(&intern.id)?;
            for (path, entry) in &mut journal {
                if let Err(error) = self.resume_migration_entry(remote, &intern.id, path, entry)
                    && !error.is::<MigrationRejected>()
                {
                    return Err(error);
                }
            }
            let (local, folders) = {
                let db = self
                    .inner
                    .db
                    .lock()
                    .map_err(|_| anyhow::anyhow!("Intern storage unavailable"))?;
                let local: BTreeMap<String,String> = files::live(&db,&intern.id)?.into_iter()
                    .map(|(path,version)| { let content = db.query_row("SELECT content FROM intern_files WHERE intern=?1 AND path=?2 AND version=?3",params![intern.id,path,version],|r|r.get(0))?; Ok((path,content)) }).collect::<Result<_>>()?;
                (local, files::folders(&db, &intern.id)?)
            };
            if local.is_empty() && folders.is_empty() && journal.is_empty() {
                continue;
            }
            let mut desired_folders = std::collections::BTreeSet::new();
            for path in folders.iter().chain(local.keys()) {
                for (end, _) in path.match_indices('/') {
                    desired_folders.insert(path[..end].to_owned());
                }
            }
            desired_folders.extend(folders);
            let mut migration = Migration {
                store: self,
                remote,
                intern: &intern.id,
                journal,
                items: BTreeMap::new(),
            };
            if let Err(error) = migration.reconcile(&local, &desired_folders, &mut moved) {
                if !error.is::<MigrationRejected>() {
                    return Err(error);
                }
                migration.reconcile(&local, &desired_folders, &mut moved)?;
            }
            let listing = remote.list(&intern.id)?;
            let folders = RemoteListing {
                folders: listing.folders.clone(),
                folder_ids: listing.folder_ids.clone(),
                files: vec![],
            };
            let final_state = index(listing)?;
            for path in &desired_folders {
                ensure!(
                    final_state.get(path).is_some_and(
                        |folder| folder.folder && folder.item == migration.items[path].item
                    ),
                    "migration folder changed before backend switch"
                );
            }
            for (path, content) in &local {
                let file = final_state
                    .get(path)
                    .context("migration file missing after reconciliation")?;
                let actual = remote.read(&intern.id, path, None)?;
                ensure!(
                    !file.folder
                        && file.item == migration.items[path].item
                        && actual.item_id == file.item.item_id
                        && actual.version == file.item.version
                        && actual.content == *content,
                    "migration file changed before backend switch"
                );
            }
            verified.push(Verified {
                intern: intern.id,
                revision: intern.revision,
                folders,
                items: final_state
                    .into_iter()
                    .filter(|(path, _)| local.contains_key(path) || desired_folders.contains(path))
                    .map(|(_, item)| item)
                    .collect(),
            });
        }
        Ok((moved, verified))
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
