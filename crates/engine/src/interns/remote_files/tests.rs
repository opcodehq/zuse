use super::*;
use crate::interns::tests::{command, config, create, worker};
use std::collections::BTreeMap;
use std::sync::Mutex;
use zuse_protocol::presentation::intern_files::{files_under, folder_confirmation, folders_under};

enum FolderOp {
    Move,
    Delete,
    MigrationDelete,
}

/// The Drive, in memory: path → versions, plus applied change ids.
#[derive(Default)]
pub(crate) struct MemoryDrive {
    files: Mutex<BTreeMap<(String, String), Vec<String>>>,
    folders: Mutex<Vec<(String, String)>>,
    changes: Mutex<BTreeMap<String, u32>>,
    fail_intern: Mutex<Option<String>>,
    identities: Mutex<BTreeMap<(String, String), String>>,
    migration_results: Mutex<BTreeMap<String, RemoteFile>>,
    migration_deleted: Mutex<std::collections::HashSet<String>>,
    drop_migration_reply: Mutex<bool>,
    race_folder: Mutex<Option<String>>,
    lost_depth_rejection: Mutex<Option<String>>,
    after_list: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    edit_on_latest_read: Mutex<Option<String>>,
    list_count: std::sync::atomic::AtomicUsize,
    delete_earlier_file: Mutex<Option<(String, String)>>,
}
impl MemoryDrive {
    fn check_folder(
        &self,
        intern: &str,
        path: &str,
        seen: &[InternFileVersion],
        operation: FolderOp,
    ) -> Result<()> {
        let listing = self.list(intern)?;
        ensure!(listing.folders.iter().any(|f| f == path), "not a folder");
        let mut current: BTreeMap<_, _> = listing
            .files
            .into_iter()
            .filter(|f| f.path.starts_with(&format!("{path}/")))
            .map(|f| (f.path, (f.version, f.item_id)))
            .collect();
        if !matches!(operation, FolderOp::MigrationDelete) {
            current.insert(path.into(), (0, listing.folder_ids.get(path).cloned()));
        }
        if !matches!(operation, FolderOp::Move) {
            current.extend(
                listing
                    .folder_ids
                    .into_iter()
                    .filter(|(child, _)| child.starts_with(&format!("{path}/")))
                    .map(|(child, id)| (child, (0, Some(id)))),
            );
        }
        let seen: BTreeMap<_, _> = seen
            .iter()
            .map(|f| (f.path.clone(), (f.version, f.item_id.clone())))
            .collect();
        ensure!(current == seen, "folder changed");
        Ok(())
    }
    fn once(&self, change: &str) -> bool {
        let mut changes = self.changes.lock().unwrap();
        if changes.contains_key(change) {
            return false;
        }
        changes.insert(change.into(), 0);
        true
    }
}
impl RemoteFiles for MemoryDrive {
    fn migration_write(
        &self,
        intern: &str,
        change: &str,
        path: &str,
        content: &str,
        expected: Option<&RemoteFile>,
    ) -> Result<RemoteFile> {
        if let Some((earlier, path)) = self
            .delete_earlier_file
            .lock()
            .unwrap()
            .take_if(|(earlier, _)| earlier != intern)
        {
            self.delete(&earlier, "drive-edit", &path, Some(1))?;
        }
        if let Some(result) = self.migration_results.lock().unwrap().get(change) {
            return Ok(result.clone());
        }
        let listing = self.list(intern)?;
        let current = listing.files.iter().find(|f| f.path == path);
        ensure!(current == expected, "migration item changed");
        let version = self.write(
            intern,
            change,
            path,
            content,
            expected.map_or(0, |f| f.version),
        )?;
        let item = self.read(intern, path, Some(version))?;
        let result = RemoteFile {
            item_id: item.item_id,
            path: path.into(),
            version,
        };
        self.migration_results
            .lock()
            .unwrap()
            .insert(change.into(), result.clone());
        if std::mem::take(&mut *self.drop_migration_reply.lock().unwrap()) {
            bail!("lost migration response");
        }
        Ok(result)
    }
    fn migration_create_folder(&self, intern: &str, change: &str, path: &str) -> Result<String> {
        if let Some(result) = self.migration_results.lock().unwrap().get(change) {
            return result.item_id.clone().context("missing folder identity");
        }
        if path.matches('/').count() > 64 {
            let mut lost = self.lost_depth_rejection.lock().unwrap();
            if let Some(original) = lost.as_deref() {
                assert_eq!(change, original);
                return Err(anyhow::anyhow!("drive_tree_too_deep").context(MigrationRejected));
            }
            *lost = Some(change.into());
            bail!("lost depth rejection");
        }
        if self
            .race_folder
            .lock()
            .unwrap()
            .take_if(|folder| folder == path)
            .is_some()
        {
            self.create_folder(intern, "foreign-create", path)?;
        }
        let listing = self.list(intern)?;
        if listing.folders.iter().any(|p| p == path) || listing.files.iter().any(|f| f.path == path)
        {
            return Err(MigrationRejected.into());
        }
        self.create_folder(intern, change, path)?;
        let id = self
            .identities
            .lock()
            .unwrap()
            .get(&(intern.into(), path.into()))
            .cloned()
            .unwrap();
        self.migration_results.lock().unwrap().insert(
            change.into(),
            RemoteFile {
                item_id: Some(id.clone()),
                path: path.into(),
                version: 0,
            },
        );
        Ok(id)
    }
    fn migration_delete(
        &self,
        intern: &str,
        change: &str,
        item: &RemoteFile,
        folder: bool,
        files: &[InternFileVersion],
    ) -> Result<()> {
        if self.migration_deleted.lock().unwrap().contains(change) {
            return Ok(());
        }
        let listing = self.list(intern)?;
        if folder {
            ensure!(
                listing.folder_ids.get(&item.path) == item.item_id.as_ref(),
                "migration folder changed"
            );
            self.check_folder(intern, &item.path, files, FolderOp::MigrationDelete)?;
            self.delete(intern, change, &item.path, None)?;
        } else {
            ensure!(
                listing.files.iter().find(|f| f.path == item.path) == Some(item),
                "migration file changed"
            );
            self.delete(intern, change, &item.path, Some(item.version))?;
        }
        self.migration_deleted.lock().unwrap().insert(change.into());
        Ok(())
    }
    fn snapshot(&self, intern: &str) -> Result<(Vec<InternFile>, usize)> {
        let listing = self.list(intern)?;
        let others = listing.files.iter().filter(|f| !reserved(&f.path)).count();
        let own = listing
            .files
            .into_iter()
            .filter(|f| reserved(&f.path))
            .map(|f| self.read(intern, &f.path, Some(f.version)))
            .collect::<Result<_>>()?;
        Ok((own, others))
    }
    fn delete_folder(
        &self,
        intern: &str,
        change: &str,
        path: &str,
        seen: &[InternFileVersion],
    ) -> Result<()> {
        self.check_folder(intern, path, seen, FolderOp::Delete)?;
        self.delete(intern, change, path, None)
    }
    fn move_folder(
        &self,
        intern: &str,
        change: &str,
        path: &str,
        to: &str,
        seen: &[InternFileVersion],
    ) -> Result<()> {
        self.check_folder(intern, path, seen, FolderOp::Move)?;
        self.rename(intern, change, path, to, None)
    }
    fn list(&self, intern: &str) -> Result<RemoteListing> {
        self.list_count
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let files = self.files.lock().unwrap();
        let mut folders: Vec<String> = self
            .folders
            .lock()
            .unwrap()
            .iter()
            .filter(|(z, _)| z == intern)
            .map(|(_, f)| f.clone())
            .collect();
        folders.sort();
        let listing = RemoteListing {
            files: files
                .iter()
                .filter(|((z, _), _)| z == intern)
                .map(|((_, path), versions)| RemoteFile {
                    item_id: self
                        .identities
                        .lock()
                        .unwrap()
                        .get(&(intern.into(), path.clone()))
                        .cloned(),
                    path: path.clone(),
                    version: versions.len() as u32,
                })
                .collect(),
            folder_ids: folders
                .iter()
                .filter_map(|folder| {
                    self.identities
                        .lock()
                        .unwrap()
                        .get(&(intern.into(), folder.clone()))
                        .cloned()
                        .map(|id| (folder.clone(), id))
                })
                .collect(),
            folders,
        };
        drop(files);
        let hook = self.after_list.lock().unwrap().take();
        if let Some(hook) = hook {
            hook();
        }
        Ok(listing)
    }
    fn read(&self, intern: &str, path: &str, version: Option<u32>) -> Result<InternFile> {
        if version.is_none()
            && self
                .edit_on_latest_read
                .lock()
                .unwrap()
                .take_if(|file| file == path)
                .is_some()
        {
            let mut files = self.files.lock().unwrap();
            let versions = files.get_mut(&(intern.into(), path.into())).unwrap();
            versions.push(versions.last().unwrap().clone());
        }
        let files = self.files.lock().unwrap();
        let versions = files
            .get(&(intern.into(), path.into()))
            .context("no such file")?;
        let version = version.unwrap_or(versions.len() as u32);
        Ok(InternFile {
            item_id: self
                .identities
                .lock()
                .unwrap()
                .get(&(intern.into(), path.into()))
                .cloned(),
            path: path.into(),
            version,
            content: versions
                .get(version as usize - 1)
                .context("no such version")?
                .clone(),
            ..Default::default()
        })
    }
    fn history(&self, intern: &str, path: &str) -> Result<Vec<u32>> {
        let len = self.files.lock().unwrap()[&(intern.into(), path.into())].len() as u32;
        Ok((1..=len).rev().collect())
    }
    fn write(
        &self,
        intern: &str,
        change: &str,
        path: &str,
        content: &str,
        expected: u32,
    ) -> Result<u32> {
        let mut files = self.files.lock().unwrap();
        let mut changes = self.changes.lock().unwrap();
        if let Some(version) = changes.get(change) {
            return Ok(*version);
        }
        ensure!(
            self.fail_intern.lock().unwrap().as_deref() != Some(intern),
            "injected upload failure"
        );
        let key = (intern.into(), path.into());
        ensure!(
            files.get(&key).map_or(0, Vec::len) == expected as usize,
            "version conflict"
        );
        let versions = files.entry(key).or_default();
        self.identities
            .lock()
            .unwrap()
            .entry((intern.into(), path.into()))
            .or_insert_with(|| uuid::Uuid::new_v4().to_string());
        versions.push(content.into());
        let version = versions.len() as u32;
        changes.insert(change.into(), version);
        Ok(version)
    }
    fn delete(&self, intern: &str, change: &str, path: &str, _expected: Option<u32>) -> Result<()> {
        if self.once(change) {
            self.identities.lock().unwrap().retain(|(z, p), _| {
                !(z == intern && (p == path || p.starts_with(&format!("{path}/"))))
            });
            self.files.lock().unwrap().retain(|(z, p), _| {
                !(z == intern && (p == path || p.starts_with(&format!("{path}/"))))
            });
            self.folders.lock().unwrap().retain(|(z, f)| {
                !(z == intern && (f == path || f.starts_with(&format!("{path}/"))))
            });
        }
        Ok(())
    }
    fn rename(
        &self,
        intern: &str,
        change: &str,
        path: &str,
        to: &str,
        _expected: Option<u32>,
    ) -> Result<()> {
        if self.once(change) {
            let remap = |p: &str| {
                if p == path {
                    Some(to.to_owned())
                } else {
                    p.strip_prefix(&format!("{path}/"))
                        .map(|tail| format!("{to}/{tail}"))
                }
            };
            let mut files = self.files.lock().unwrap();
            let moved: Vec<_> = files
                .iter()
                .filter_map(|((z, p), v)| {
                    (z == intern)
                        .then(|| remap(p).map(|to| ((z.clone(), p.clone()), to, v.clone())))
                        .flatten()
                })
                .collect();
            for ((z, p), to, versions) in moved {
                files.remove(&(z.clone(), p));
                files.insert((z, to), versions);
            }
            for (z, p) in self.folders.lock().unwrap().iter_mut() {
                if z == intern
                    && let Some(to) = remap(p)
                {
                    *p = to;
                }
            }
            let mut ids = self.identities.lock().unwrap();
            let moved: Vec<_> = ids
                .iter()
                .filter_map(|((z, p), id)| {
                    (z == intern)
                        .then(|| remap(p).map(|to| ((z.clone(), p.clone()), to, id.clone())))
                        .flatten()
                })
                .collect();
            for ((z, p), to, id) in moved {
                ids.remove(&(z.clone(), p));
                ids.insert((z, to), id);
            }
        }
        Ok(())
    }
    fn create_folder(&self, intern: &str, change: &str, path: &str) -> Result<()> {
        if self.once(change) {
            self.identities
                .lock()
                .unwrap()
                .entry((intern.into(), path.into()))
                .or_insert_with(|| uuid::Uuid::new_v4().to_string());
            self.folders
                .lock()
                .unwrap()
                .push((intern.into(), path.into()));
        }
        Ok(())
    }
}

fn local_rows(store: &Interns) -> i64 {
    store
        .inner
        .db
        .lock()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM intern_files", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn rejected_test_writes_never_acquire_success_receipts() {
    let drive = MemoryDrive::default();
    let write = |change, text, expected| drive.write("z", change, "a.md", text, expected);
    assert_eq!(write("first", "one", 0).unwrap(), 1);
    for _ in 0..2 {
        assert_eq!(
            write("rejected", "no", 0).unwrap_err().to_string(),
            "version conflict"
        );
    }
    assert_eq!(write("second", "two", 1).unwrap(), 2);
    assert_eq!(write("first", "one", 0).unwrap(), 1);
    assert_eq!(drive.read("z", "a.md", None).unwrap().content, "two");
    assert!(drive.write("z", "missing", "missing.md", "no", 2).is_err());
    assert_eq!(drive.list("z").unwrap().files.len(), 1);
}

#[test]
fn listings_compare_with_stored_metadata_not_the_captured_intern() {
    let dir = tempfile::tempdir().unwrap();
    let store = Interns::open(dir.path(), "local").unwrap();
    let drive = Arc::new(MemoryDrive::default());
    store.use_remote_files(drive.clone()).unwrap();
    create(&store, "release");
    let captured = store.get("release").unwrap();
    drive.create_folder("release", "new", "x").unwrap();
    store.files("release", false).unwrap();
    assert!(store.get("release").unwrap().folders.contains(&"x".into()));
    let changes = store.watch();
    drive.delete("release", "remove", "x", None).unwrap();
    store
        .remote_listing_files(drive.as_ref(), &captured, false)
        .unwrap();
    assert!(changes.has_changed().unwrap());
    assert_eq!(
        store.get("release").unwrap().folder_ids,
        captured.folder_ids
    );
    let unchanged = store.watch();
    store.files("release", false).unwrap();
    assert!(!unchanged.has_changed().unwrap());
}

#[test]
fn listing_and_cache_are_ordered_per_intern_without_holding_sqlite() {
    let dir = tempfile::tempdir().unwrap();
    let store = Interns::open(dir.path(), "local").unwrap();
    let drive = Arc::new(MemoryDrive::default());
    store.use_remote_files(drive.clone()).unwrap();
    create(&store, "release");
    let (listed, snapshot) = std::sync::mpsc::channel();
    let (resume, paused) = std::sync::mpsc::channel();
    *drive.after_list.lock().unwrap() = Some(Box::new(move || {
        listed.send(()).unwrap();
        paused.recv().unwrap();
    }));
    let first = store.clone();
    let request = std::thread::spawn(move || first.files("release", false));
    snapshot
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    assert!(store.inner.db.try_lock().is_ok());
    assert!(store.listing_gate("release").try_lock().is_err());
    assert!(store.listing_gate("other").try_lock().is_ok());
    drive.delete("release", "remove", "reports", None).unwrap();
    drive
        .create_folder("release", "replace", "reports")
        .unwrap();
    let second = store.clone();
    let replacement = std::thread::spawn(move || second.files("release", false));
    resume.send(()).unwrap();
    request.join().unwrap().unwrap();
    replacement.join().unwrap().unwrap();
    assert_eq!(
        store.get("release").unwrap().folder_ids,
        Some(drive.list("release").unwrap().folder_ids)
    );
}

#[test]
fn cloud_intern_files_live_on_the_drive_and_none_on_this_computer() {
    let dir = tempfile::tempdir().unwrap();
    let store = Interns::open(dir.path(), "local").unwrap();
    let drive = Arc::new(MemoryDrive::default());
    store.use_remote_files(drive.clone()).unwrap();
    create(&store, "release");
    assert_eq!(local_rows(&store), 0);
    let notes = store.file("release", files::NOTES_FILE).unwrap();
    assert_eq!((notes.version, notes.content.as_str()), (1, ""));
    let write = command(
        "release",
        "notes",
        InternAction::WriteFile {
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
            InternAction::WriteFile {
                path: "reports/day-1.md".into(),
                content: "green".into(),
                expected_version: 0,
            },
        ))
        .unwrap();
    let (own, others) = store.turn_files("release").unwrap();
    assert_eq!(own.len(), RESERVED_FILES.len());
    assert_eq!(others, 1);
    assert!(own.iter().any(|f| f.content == "ship friday"));
    // The Intern's own files can't be deleted; history opens old versions.
    assert!(
        store
            .command(command(
                "release",
                "drop-notes",
                InternAction::DeleteFile {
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
fn failed_migration_preserves_all_local_files_and_reconciles_retry_changes() {
    let dir = tempfile::tempdir().unwrap();
    let store = Interns::open(dir.path(), "local").unwrap();
    create(&store, "first");
    create(&store, "second");
    let ids: Vec<_> = store.list().unwrap().into_iter().map(|z| z.id).collect();
    let first = &ids[0];
    let second = &ids[1];
    store
        .command(command(
            first,
            "implicit-parents",
            InternAction::WriteFile {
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
            InternAction::CreateFolder {
                path: "implicit-parent/empty".into(),
            },
        ))
        .unwrap();
    store
        .command(command(
            first,
            "draft",
            InternAction::WriteFile {
                path: "reports/draft.md".into(),
                content: "draft".into(),
                expected_version: 0,
            },
        ))
        .unwrap();
    let before = local_rows(&store);
    let drive = Arc::new(MemoryDrive::default());
    *drive.fail_intern.lock().unwrap() = Some(second.clone());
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
            InternAction::WriteFile {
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
            InternAction::DeleteFile {
                path: "reports/draft.md".into(),
                expected_version: 1,
            },
        ))
        .unwrap();
    *drive.fail_intern.lock().unwrap() = None;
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
            .keys()
            .all(|id| id.len() <= 256)
    );
}

#[test]
fn folder_mutations_reject_reserved_files_and_stale_snapshots() {
    let dir = tempfile::tempdir().unwrap();
    let store = Interns::open(dir.path(), "local").unwrap();
    store
        .use_remote_files(Arc::new(MemoryDrive::default()))
        .unwrap();
    create(&store, "release");
    for action in [
        InternAction::DeleteFolder {
            path: files::RULES_FILE.into(),
            files: vec![],
        },
        InternAction::MoveFolder {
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
            InternAction::WriteFile {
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
                InternAction::DeleteFolder {
                    path: "reports".into(),
                    files: vec![]
                }
            ))
            .is_err()
    );
    assert!(store.file("release", "reports/a.md").is_ok());
    let file = store.file("release", "reports/a.md").unwrap();
    let folders = store.get("release").unwrap().folder_ids;
    store
        .command(command(
            "release",
            "move-reports",
            InternAction::MoveFolder {
                path: "reports".into(),
                to: "archive".into(),
                files: folder_confirmation(
                    &files_under(std::slice::from_ref(&file), "reports"),
                    "reports",
                    &[],
                    folders.as_ref(),
                ),
            },
        ))
        .unwrap();
    let moved = store.file("release", "archive/a.md").unwrap();
    assert_eq!(moved.version, file.version);
    assert_eq!(moved.item_id, file.item_id);
    assert!(store.file("release", "reports/a.md").is_err());
}

#[test]
fn delete_confirms_root_and_nested_folders_from_the_shown_drive_listing() {
    let dir = tempfile::tempdir().unwrap();
    let store = Interns::open(dir.path(), "local").unwrap();
    create(&store, "release");
    assert!(store.get("release").unwrap().folder_ids.is_none());
    let drive = Arc::new(MemoryDrive::default());
    store.use_remote_files(drive.clone()).unwrap();
    let original = store.get("release").unwrap().folder_ids.unwrap();
    assert_eq!(original, drive.list("release").unwrap().folder_ids);
    drive.create_folder("release", "new", "reports/a").unwrap();
    drive
        .create_folder("release", "nested", "reports/a/b")
        .unwrap();
    store.files("release", false).unwrap();
    let shown = store.get("release").unwrap();
    let folders = folders_under(&shown.folders, "reports");
    let ids = shown.folder_ids.as_ref();
    let seen = folder_confirmation(&[], "reports", &folders, ids);
    assert_eq!(seen.len(), 3);
    assert!(
        seen.iter()
            .all(|entry| entry.version == 0 && entry.item_id.is_some())
    );
    assert!(folder_confirmation(&[], "reports", &folders, None).is_empty());
    let moving = folder_confirmation(&[], "reports", &[], ids);
    assert_eq!(moving, seen[..1]);
    drive
        .delete("release", "drop", "reports/a/b", None)
        .unwrap();
    drive
        .create_folder("release", "recreated", "reports/a/b")
        .unwrap();
    assert!(
        drive
            .delete_folder("release", "stale", "reports", &seen)
            .is_err()
    );
    store.files("release", false).unwrap();
    let updated = store.get("release").unwrap();
    let confirmed = folder_confirmation(&[], "reports", &folders, updated.folder_ids.as_ref());
    drive
        .delete_folder("release", "confirmed", "reports", &confirmed)
        .unwrap();
    drive
        .create_folder("release", "replacement", "reports")
        .unwrap();
    assert!(
        drive
            .move_folder("release", "stale-move", "reports", "archive", &moving)
            .is_err()
    );
    assert!(
        drive
            .delete_folder("release", "stale-delete", "reports", &moving)
            .is_err()
    );
}

#[test]
fn files_kept_on_this_computer_move_to_the_drive_once() {
    let dir = tempfile::tempdir().unwrap();
    let store = Interns::open(dir.path(), "local").unwrap();
    create(&store, "release");
    store
        .command(command(
            "release",
            "notes",
            InternAction::WriteFile {
                path: files::NOTES_FILE.into(),
                content: "plan".into(),
                expected_version: 1,
            },
        ))
        .unwrap();
    let before = local_rows(&store);
    assert!(before > 0);
    let drive = Arc::new(MemoryDrive::default());
    assert_eq!(
        store.use_remote_files(drive.clone()).unwrap(),
        RESERVED_FILES.len()
    );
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
    assert_eq!(store.move_files_to(drive.as_ref()).unwrap().0, 0);
    let recovered: i64 = store
        .inner
        .db
        .lock()
        .unwrap()
        .query_row(
            "SELECT COUNT(*) FROM intern_files_cutover_recovery",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(recovered, before);
}

#[test]
fn deleting_a_intern_purges_only_its_cutover_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let store = Interns::open(dir.path(), "local").unwrap();
    create(&store, "before");
    store
        .command(command("before", "before-delete", InternAction::Delete))
        .unwrap();
    for id in ["keep", "remove"] {
        create(&store, id);
        store
            .command(command(
                id,
                &format!("write-{id}"),
                InternAction::WriteFile {
                    path: "draft.md".into(),
                    expected_version: 0,
                    content: "private".into(),
                },
            ))
            .unwrap();
        store
            .command(command(
                id,
                &format!("delete-{id}"),
                InternAction::DeleteFile {
                    path: "draft.md".into(),
                    expected_version: 1,
                },
            ))
            .unwrap();
    }
    store
        .use_remote_files(Arc::new(MemoryDrive::default()))
        .unwrap();
    let retained = |table: &str| -> Vec<String> {
        let db = store.inner.db.lock().unwrap();
        let mut stmt = db
            .prepare(&format!(
                "SELECT DISTINCT intern FROM {table}_cutover_recovery ORDER BY intern"
            ))
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    };
    for table in CUTOVER_TABLES {
        assert_eq!(retained(table), ["keep", "remove"]);
    }
    store
        .command(command("remove", "forget", InternAction::Delete))
        .unwrap();
    for table in CUTOVER_TABLES {
        assert_eq!(retained(table), ["keep"]);
    }
}

#[test]
fn cutover_keeps_recovery_rows_when_an_earlier_intern_changes() {
    let dir = tempfile::tempdir().unwrap();
    let store = Interns::open(dir.path(), "local").unwrap();
    create(&store, "first");
    create(&store, "second");
    let first = store.list().unwrap()[0].id.clone();
    store
        .command(command(
            &first,
            "local",
            InternAction::WriteFile {
                path: "draft.md".into(),
                content: "recover me".into(),
                expected_version: 0,
            },
        ))
        .unwrap();
    let drive = Arc::new(MemoryDrive::default());
    *drive.delete_earlier_file.lock().unwrap() = Some((first.clone(), "draft.md".into()));
    store.use_remote_files(drive.clone()).unwrap();
    assert!(store.files_are_remote());
    assert_eq!(local_rows(&store), 0);
    assert!(store.file(&first, "draft.md").is_err());
    drop(store);
    let reopened = Interns::open(dir.path(), "local").unwrap();
    reopened.use_remote_files(drive.clone()).unwrap();
    assert!(drive.read(&first, "draft.md", None).is_err());
    let recovered: String = reopened
        .inner
        .db
        .lock()
        .unwrap()
        .query_row(
            "SELECT content FROM intern_files_cutover_recovery WHERE intern=?1 AND path='draft.md'",
            [&first],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(recovered, "recover me");
}

#[test]
fn migration_preserves_foreign_items_and_new_file_lifetimes() {
    let dir = tempfile::tempdir().unwrap();
    let store = Interns::open(dir.path(), "local").unwrap();
    create(&store, "first");
    create(&store, "second");
    store
        .command(command(
            "first",
            "write-x",
            InternAction::WriteFile {
                path: "x.md".into(),
                content: "same text".into(),
                expected_version: 0,
            },
        ))
        .unwrap();
    let drive = Arc::new(MemoryDrive::default());
    *drive.fail_intern.lock().unwrap() = Some("second".into());
    assert!(store.use_remote_files(drive.clone()).is_err());
    let old_id = drive.read("first", "x.md", None).unwrap().item_id;
    drive
        .write("first", "foreign-file", "foreign.md", "keep", 0)
        .unwrap();
    drive
        .create_folder("first", "foreign-folder", "foreign-folder")
        .unwrap();
    store
        .command(command(
            "first",
            "delete-x",
            InternAction::DeleteFile {
                path: "x.md".into(),
                expected_version: 1,
            },
        ))
        .unwrap();
    assert!(store.use_remote_files(drive.clone()).is_err());
    assert!(drive.read("first", "x.md", None).is_err());
    store
        .command(command(
            "first",
            "recreate-x",
            InternAction::WriteFile {
                path: "x.md".into(),
                content: "same text".into(),
                expected_version: 2,
            },
        ))
        .unwrap();
    *drive.fail_intern.lock().unwrap() = None;
    store.use_remote_files(drive.clone()).unwrap();
    let file = drive.read("first", "x.md", None).unwrap();
    assert_eq!(file.content, "same text");
    assert_ne!(file.item_id, old_id);
    assert_eq!(
        drive.read("first", "foreign.md", None).unwrap().content,
        "keep"
    );
    assert!(
        drive
            .list("first")
            .unwrap()
            .folders
            .contains(&"foreign-folder".into())
    );
}

#[test]
fn migration_resolves_owned_file_and_folder_type_conflicts() {
    let dir = tempfile::tempdir().unwrap();
    let store = Interns::open(dir.path(), "local").unwrap();
    create(&store, "first");
    create(&store, "second");
    store
        .command(command(
            "first",
            "x",
            InternAction::WriteFile {
                path: "x".into(),
                content: "file".into(),
                expected_version: 0,
            },
        ))
        .unwrap();
    let drive = Arc::new(MemoryDrive::default());
    *drive.fail_intern.lock().unwrap() = Some("second".into());
    assert!(store.use_remote_files(drive.clone()).is_err());
    store
        .command(command(
            "first",
            "drop-x",
            InternAction::DeleteFile {
                path: "x".into(),
                expected_version: 1,
            },
        ))
        .unwrap();
    store
        .command(command(
            "first",
            "nested",
            InternAction::WriteFile {
                path: "x/a.md".into(),
                content: "child".into(),
                expected_version: 0,
            },
        ))
        .unwrap();
    assert!(store.use_remote_files(drive.clone()).is_err());
    assert_eq!(
        drive.read("first", "x/a.md", None).unwrap().content,
        "child"
    );
    let seen = vec![InternFileVersion {
        item_id: None,
        path: "x/a.md".into(),
        version: 1,
    }];
    store
        .command(command(
            "first",
            "drop-folder",
            InternAction::DeleteFolder {
                path: "x".into(),
                files: seen,
            },
        ))
        .unwrap();
    store
        .command(command(
            "first",
            "file-again",
            InternAction::WriteFile {
                path: "x".into(),
                content: "again".into(),
                expected_version: 2,
            },
        ))
        .unwrap();
    *drive.fail_intern.lock().unwrap() = None;
    store.use_remote_files(drive.clone()).unwrap();
    assert_eq!(drive.read("first", "x", None).unwrap().content, "again");
    assert!(!drive.list("first").unwrap().folders.contains(&"x".into()));
}

#[test]
fn confirmed_folder_move_preserves_nested_file_identity() {
    let drive = MemoryDrive::default();
    drive.create_folder("z", "folder", "reports").unwrap();
    drive
        .create_folder("z", "nested-folder", "reports/nested")
        .unwrap();
    drive
        .write("z", "file", "reports/nested/a.md", "text", 0)
        .unwrap();
    let before = drive.read("z", "reports/nested/a.md", None).unwrap();
    let seen = vec![InternFileVersion {
        item_id: before.item_id.clone(),
        path: before.path.clone(),
        version: before.version,
    }];
    let ids = drive.list("z").unwrap().folder_ids;
    let seen = folder_confirmation(&seen, "reports", &[], Some(&ids));
    drive
        .move_folder("z", "move", "reports", "handoffs", &seen)
        .unwrap();
    let after = drive.read("z", "handoffs/nested/a.md", None).unwrap();
    assert_eq!(after.item_id, before.item_id);
    assert_eq!(after.content, "text");
    assert!(
        drive
            .list("z")
            .unwrap()
            .folders
            .contains(&"handoffs/nested".into())
    );
}

#[test]
fn a_lost_depth_rejection_replays_once_then_reconciles_the_corrected_tree() {
    let dir = tempfile::tempdir().unwrap();
    let store = Interns::open(dir.path(), "local").unwrap();
    create(&store, "release");
    let path = ["x"; 66].join("/");
    store
        .command(command(
            "release",
            "deep",
            InternAction::CreateFolder { path: path.clone() },
        ))
        .unwrap();
    let drive = Arc::new(MemoryDrive::default());
    assert_eq!(
        store
            .use_remote_files(drive.clone())
            .unwrap_err()
            .to_string(),
        "lost depth rejection"
    );
    assert!(!store.files_are_remote());
    store
        .command(command(
            "release",
            "fix",
            InternAction::DeleteFolder {
                path,
                files: vec![],
            },
        ))
        .unwrap();
    store.use_remote_files(drive.clone()).unwrap();
    assert_eq!(
        drive.list("release").unwrap().folders,
        ["handoffs", "reports"]
    );
    assert_eq!(local_rows(&store), 0);
}

#[test]
fn migration_reconciles_after_a_rejected_folder_create() {
    let dir = tempfile::tempdir().unwrap();
    let store = Interns::open(dir.path(), "local").unwrap();
    create(&store, "release");
    let drive = Arc::new(MemoryDrive::default());
    *drive.race_folder.lock().unwrap() = Some("reports".into());
    store.use_remote_files(drive.clone()).unwrap();
    assert!(drive.changes.lock().unwrap().contains_key("foreign-create"));
    assert_eq!(local_rows(&store), 0);
}

#[test]
fn migration_checks_the_latest_version_even_when_content_matches() {
    let dir = tempfile::tempdir().unwrap();
    let store = Interns::open(dir.path(), "local").unwrap();
    create(&store, "release");
    let drive = Arc::new(MemoryDrive::default());
    *drive.edit_on_latest_read.lock().unwrap() = Some(files::NOTES_FILE.into());
    assert!(store.use_remote_files(drive.clone()).is_err());
    assert_eq!(
        drive
            .read("release", files::NOTES_FILE, None)
            .unwrap()
            .version,
        2
    );
    assert!(local_rows(&store) > 0);
    assert!(!store.files_are_remote());
    drive
        .list_count
        .store(0, std::sync::atomic::Ordering::Relaxed);
    store.use_remote_files(drive.clone()).unwrap();
    assert_eq!(
        drive.list_count.load(std::sync::atomic::Ordering::Relaxed),
        3
    );
}

#[test]
fn migration_delete_requires_an_exact_descendant_folder_snapshot() {
    let drive = MemoryDrive::default();
    let root = drive.migration_create_folder("z", "root", "x").unwrap();
    let child = drive.migration_create_folder("z", "child", "x/y").unwrap();
    let item = RemoteFile {
        item_id: Some(root),
        version: 0,
        path: "x".into(),
    };
    let seen = [InternFileVersion {
        item_id: Some(child),
        version: 0,
        path: "x/y".into(),
    }];
    assert!(
        drive
            .migration_delete("z", "missing", &item, true, &[])
            .is_err()
    );
    drive.delete("z", "drop", "x/y", None).unwrap();
    drive.create_folder("z", "replacement", "x/y").unwrap();
    assert!(
        drive
            .migration_delete("z", "changed", &item, true, &seen)
            .is_err()
    );
    assert!(drive.list("z").unwrap().folder_ids.contains_key("x/y"));
}

#[test]
fn migration_recovers_a_committed_operation_after_its_reply_is_lost() {
    let dir = tempfile::tempdir().unwrap();
    let store = Interns::open(dir.path(), "local").unwrap();
    create(&store, "release");
    let drive = Arc::new(MemoryDrive::default());
    *drive.drop_migration_reply.lock().unwrap() = true;
    assert!(store.use_remote_files(drive.clone()).is_err());
    assert!(local_rows(&store) > 0);
    let before = drive.list("release").unwrap();
    store.use_remote_files(drive.clone()).unwrap();
    let after = drive.list("release").unwrap();
    for file in before.files {
        assert!(after.files.contains(&file));
    }
    assert_eq!(local_rows(&store), 0);
}

#[test]
fn migration_fails_closed_on_foreign_type_conflicts() {
    let dir = tempfile::tempdir().unwrap();
    let store = Interns::open(dir.path(), "local").unwrap();
    create(&store, "release");
    store
        .command(command(
            "release",
            "child",
            InternAction::WriteFile {
                path: "x/a.md".into(),
                content: "local".into(),
                expected_version: 0,
            },
        ))
        .unwrap();
    let drive = Arc::new(MemoryDrive::default());
    drive
        .write("release", "foreign", "x", "foreign", 0)
        .unwrap();
    assert!(store.use_remote_files(drive.clone()).is_err());
    assert_eq!(drive.read("release", "x", None).unwrap().content, "foreign");
    assert_eq!(store.file("release", "x/a.md").unwrap().content, "local");
    assert!(!store.files_are_remote());
}

#[test]
fn folder_confirmation_rejects_a_recreated_file_with_the_same_version() {
    let drive = MemoryDrive::default();
    drive.create_folder("z", "f", "reports").unwrap();
    drive.write("z", "a", "reports/a.md", "old", 0).unwrap();
    let old = drive.read("z", "reports/a.md", None).unwrap();
    let seen = vec![InternFileVersion {
        item_id: old.item_id,
        path: old.path,
        version: old.version,
    }];
    let ids = drive.list("z").unwrap().folder_ids;
    let seen = folder_confirmation(&seen, "reports", &[], Some(&ids));
    drive.delete("z", "d", "reports/a.md", Some(1)).unwrap();
    drive
        .write("z", "b", "reports/a.md", "replacement", 0)
        .unwrap();
    assert!(
        drive
            .delete_folder("z", "delete", "reports", &seen)
            .is_err()
    );
    assert!(
        drive
            .move_folder("z", "move", "reports", "handoffs", &seen)
            .is_err()
    );
    assert_eq!(
        drive.read("z", "reports/a.md", None).unwrap().content,
        "replacement"
    );
}

/// It runs every few seconds on every cloud Intern's computer, and each file
/// is a request to the server (EGRESS-17).
#[tokio::test]
async fn checking_threads_on_this_computer_asks_the_server_for_no_file() {
    let dir = tempfile::tempdir().unwrap();
    let store = Interns::open(dir.path(), "local").unwrap();
    let drive = Arc::new(MemoryDrive::default());
    store.use_remote_files(drive.clone()).unwrap();
    create(&store, "release");
    store
        .command(command(
            "release",
            "delegate",
            InternAction::Delegate {
                issue_id: None,
                worker: worker(),
                model: config().coordinator_model,
                reasoning: None,
                base: "main".into(),
            },
        ))
        .unwrap();
    drive
        .write("release", "rules", files::WORKERS_FILE, "Test first.", 1)
        .unwrap();
    let asked = || drive.list_count.load(std::sync::atomic::Ordering::Relaxed);
    let before = asked();
    let ready = store.sync_worker_bindings().await.unwrap();
    assert!(ready.contains(&("local".into(), "worker".into())));
    assert_eq!(asked(), before);
    assert_eq!(store.worker_rules("release").unwrap(), "Test first.");
}
