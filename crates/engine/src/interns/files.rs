//! An Intern's files as a tree. Files are versioned rows in `intern_files`;
//! folders are the parent paths of live files plus the folders a person
//! created, kept in `intern_folders` so an empty one stays put. Deleting a
//! file writes a new, empty version and records it in
//! `intern_file_deletions`, so history and restore work across deletes and an
//! older engine reading the same database sees an empty file instead of
//! failing. Folder moves and deletes name every file they touch at the
//! version the caller saw, and run in the command's transaction, so a file
//! added or edited meanwhile, or one a client didn't show, is never swept up.
//! When a version was written is kept beside it in `intern_file_times`, not as
//! a column: older engines share this database and insert whole rows.
use super::*;
use std::collections::BTreeMap;

/// The user's standing rules for the coordinator. Only people edit it.
pub(crate) const RULES_FILE: &str = "AGENTS.md";
/// Rules prepended to every thread's prompt.
pub(crate) const WORKERS_FILE: &str = "WORKERS.md";
/// Notes the coordinator keeps and the user can edit; context, not rules.
pub(crate) const NOTES_FILE: &str = "NOTES.md";
pub(crate) const DIGEST_FILE: &str = "DIGEST.md";

pub(crate) use zuse_protocol::interns::RESERVED_FILES as RESERVED;

/// Folders a new Intern starts with. Files are text, so there is no folder
/// for images.
pub(super) const DEFAULT_FOLDERS: [&str; 2] = ["handoffs", "reports"];

const PATH_MAX: usize = 256;

pub(super) fn create_tables(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS intern_folders(intern TEXT NOT NULL, path TEXT NOT NULL,
            PRIMARY KEY(intern,path));
        CREATE TABLE IF NOT EXISTS intern_file_deletions(intern TEXT NOT NULL, path TEXT NOT NULL,
            version INTEGER NOT NULL, PRIMARY KEY(intern,path,version));
        CREATE TABLE IF NOT EXISTS intern_file_times(intern TEXT NOT NULL, path TEXT NOT NULL,
            version INTEGER NOT NULL, at INTEGER NOT NULL, PRIMARY KEY(intern,path,version));",
    )?;
    Ok(())
}

/// Whether `path` may be stored at all: relative, `/`-separated, without
/// empty, `.` or `..` segments or backslashes. Paths saved before stricter
/// rules existed keep passing this, so they stay editable.
pub(super) fn check_stored(path: &str) -> Result<()> {
    ensure!(
        !path.is_empty()
            && path.len() <= PATH_MAX
            && !path.starts_with('/')
            && path
                .split('/')
                .all(|p| !p.is_empty() && p != "." && p != ".." && !p.contains('\\')),
        "invalid Intern file path"
    );
    Ok(())
}

/// Whether a new file or folder may take `path`: the stored rules, plus no
/// control characters and no spaces around a name, and not a guide.
fn check_new(path: &str) -> Result<()> {
    check_stored(path)?;
    ensure!(
        path.split('/')
            .all(|p| p.trim() == p && !p.chars().any(char::is_control)),
        "invalid Intern file path {path:?}: names can't start or end with spaces or hold control characters"
    );
    ensure!(
        !path.starts_with(guide::GUIDE_DIR) && path != guide::GUIDE_DIR.trim_end_matches('/'),
        "{path} is a read-only guide"
    );
    Ok(())
}

fn check_not_reserved(path: &str) -> Result<()> {
    ensure!(
        !RESERVED.contains(&path),
        "{path} is one of the Intern's own files: edit it, but it can't be moved, deleted or replaced"
    );
    Ok(())
}

/// Each live file's newest version; deleted files are left out.
pub(super) fn live(db: &Connection, intern: &str) -> Result<BTreeMap<String, u32>> {
    let mut stmt = db.prepare_cached(
        "SELECT f.path,f.version FROM intern_files f WHERE f.intern=?1
           AND f.version=(SELECT MAX(version) FROM intern_files WHERE intern=f.intern AND path=f.path)
           AND NOT EXISTS(SELECT 1 FROM intern_file_deletions d
               WHERE d.intern=f.intern AND d.path=f.path AND d.version=f.version)",
    )?;
    Ok(stmt
        .query_map([intern], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

impl Interns {
    /// The Intern's standing rules for its threads, empty when it has none.
    pub(super) fn worker_rules(&self, id: &str) -> Result<String> {
        let (files, _) = self.turn_files(id)?;
        let rules = files.into_iter().find(|file| file.path == WORKERS_FILE);
        Ok(rules.map(|file| file.content).unwrap_or_default())
    }

    /// What a coordinator turn reads, in one statement so it is one
    /// snapshot: the reserved files with their text, and how many other live
    /// files there are. Other files' text is never read here.
    pub(super) fn turn_files(&self, id: &str) -> Result<(Vec<InternFile>, usize)> {
        if let Some(remote) = self.remote_files() {
            return Self::remote_turn_files(remote.as_ref(), id);
        }
        let db = self
            .inner
            .db
            .lock()
            .map_err(|_| anyhow::anyhow!("Intern storage unavailable"))?;
        // A backend switch can finish while this reader waits for SQLite.
        if let Some(remote) = self.remote_files() {
            drop(db);
            return Self::remote_turn_files(remote.as_ref(), id);
        }
        let mut stmt = db.prepare_cached(
            "SELECT f.path,f.version,CASE WHEN f.path IN (?2,?3,?4,?5,?6,?7,?8,?9) THEN f.content END
             FROM intern_files f WHERE f.intern=?1
               AND f.version=(SELECT MAX(version) FROM intern_files WHERE intern=f.intern AND path=f.path)
               AND NOT EXISTS(SELECT 1 FROM intern_file_deletions d
                   WHERE d.intern=f.intern AND d.path=f.path AND d.version=f.version)",
        )?;
        let rows = stmt.query_map(
            params![
                id,
                RESERVED[0],
                RESERVED[1],
                RESERVED[2],
                RESERVED[3],
                RESERVED[4],
                RESERVED[5],
                RESERVED[6],
                RESERVED[7]
            ],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, u32>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            },
        )?;
        let (mut reserved, mut others) = (vec![], 0);
        for row in rows {
            match row? {
                (path, version, Some(content)) => reserved.push(InternFile {
                    path,
                    version,
                    content,
                    ..Default::default()
                }),
                _ => others += 1,
            }
        }
        Ok((reserved, others))
    }
}

/// Folders people created, sorted.
pub(super) fn folders(db: &Connection, intern: &str) -> Result<Vec<String>> {
    let mut stmt =
        db.prepare_cached("SELECT path FROM intern_folders WHERE intern=?1 ORDER BY path")?;
    Ok(stmt
        .query_map([intern], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

/// The newest version of `path`, deleted or not, and whether it is deleted.
fn newest(db: &Connection, intern: &str, path: &str) -> Result<(u32, bool)> {
    let version: u32 = db.query_row(
        "SELECT COALESCE(MAX(version),0) FROM intern_files WHERE intern=?1 AND path=?2",
        params![intern, path],
        |r| r.get(0),
    )?;
    Ok((version, is_deletion(db, intern, path, version)?))
}

pub(super) fn is_deletion(db: &Connection, intern: &str, path: &str, version: u32) -> Result<bool> {
    Ok(db
        .query_row(
            "SELECT 1 FROM intern_file_deletions WHERE intern=?1 AND path=?2 AND version=?3",
            params![intern, path, version],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

fn is_folder(db: &Connection, intern: &str, path: &str) -> Result<bool> {
    let inside = format!("{path}/");
    Ok(folders(db, intern)?
        .iter()
        .any(|f| f == path || f.starts_with(&inside))
        || live(db, intern)?.keys().any(|f| f.starts_with(&inside)))
}

/// Refuses `path` for a new file or folder when a file or folder is already
/// there, or when one of its parents is a file.
fn check_free(db: &Connection, intern: &str, path: &str) -> Result<()> {
    let files = live(db, intern)?;
    ensure!(!files.contains_key(path), "{path} already exists");
    ensure!(
        !is_folder(db, intern, path)?,
        "a folder named {path} already exists"
    );
    for (end, _) in path.match_indices('/') {
        let parent = &path[..end];
        ensure!(
            !files.contains_key(parent),
            "{parent} is a file, so it can't hold {path}"
        );
    }
    Ok(())
}

/// Checks a write before it lands: a path without a live file is a new file
/// and must be free. Returns the version the write replaces.
pub(super) fn check_write(tx: &rusqlite::Transaction<'_>, intern: &str, path: &str) -> Result<u32> {
    check_stored(path)?;
    ensure!(
        !path.starts_with(guide::GUIDE_DIR),
        "{path} is a read-only guide"
    );
    let (version, deleted) = newest(tx, intern, path)?;
    if version == 0 || deleted {
        if !RESERVED.contains(&path) {
            check_new(path)?;
        }
        check_free(tx, intern, path)?;
    }
    Ok(version)
}

pub(super) fn conflict(path: &str, expected: u32, version: u32) -> anyhow::Error {
    anyhow::anyhow!(
        "Intern file version conflict on {path}: expected {expected}, current version is {version}. Re-read it with intern_files and merge before writing"
    )
}

pub(super) fn insert(
    tx: &rusqlite::Transaction<'_>,
    intern: &str,
    path: &str,
    version: u32,
    content: &str,
) -> Result<()> {
    tx.execute(
        "INSERT INTO intern_files VALUES(?1,?2,?3,?4)",
        params![intern, path, version, content],
    )?;
    dated(tx, intern, path, version, crate::now_ms())
}

fn dated(
    tx: &rusqlite::Transaction<'_>,
    intern: &str,
    path: &str,
    version: u32,
    at: i64,
) -> Result<()> {
    tx.execute(
        "INSERT OR REPLACE INTO intern_file_times VALUES(?1,?2,?3,?4)",
        params![intern, path, version, at],
    )?;
    Ok(())
}

/// Deletes a live file as a new, empty version. Returns its last content.
pub(super) fn delete_file(
    tx: &rusqlite::Transaction<'_>,
    intern: &str,
    path: &str,
    expected: u32,
) -> Result<String> {
    check_not_reserved(path)?;
    let (version, deleted) = newest(tx, intern, path)?;
    ensure!(version > 0 && !deleted, "no Intern file at {path}");
    if version != expected {
        return Err(conflict(path, expected, version));
    }
    let content: String = tx.query_row(
        "SELECT content FROM intern_files WHERE intern=?1 AND path=?2 AND version=?3",
        params![intern, path, version],
        |r| r.get(0),
    )?;
    insert(tx, intern, path, version + 1, "")?;
    tx.execute(
        "INSERT INTO intern_file_deletions VALUES(?1,?2,?3)",
        params![intern, path, version + 1],
    )?;
    Ok(content)
}

/// Moves a live file to `to`, continuing any history a deleted file there
/// left. It keeps its date, or stays without one: moving a file does not
/// change what it says.
fn relocate(
    tx: &rusqlite::Transaction<'_>,
    intern: &str,
    path: &str,
    to: &str,
    expected: u32,
) -> Result<()> {
    let content = delete_file(tx, intern, path, expected)?;
    check_free(tx, intern, to)?;
    let version = check_write(tx, intern, to)? + 1;
    insert(tx, intern, to, version, &content)?;
    tx.execute(
        "DELETE FROM intern_file_times WHERE intern=?1 AND path=?2 AND version=?3",
        params![intern, to, version],
    )?;
    tx.execute(
        "INSERT INTO intern_file_times SELECT intern,?4,?5,at FROM intern_file_times WHERE intern=?1 AND path=?2 AND version=?3",
        params![intern, path, expected, to, version],
    )?;
    Ok(())
}

pub(super) fn move_file(
    tx: &rusqlite::Transaction<'_>,
    intern: &str,
    path: &str,
    to: &str,
    expected: u32,
) -> Result<()> {
    ensure!(path != to, "{path} is already there");
    check_not_reserved(to)?;
    check_new(to)?;
    relocate(tx, intern, path, to, expected)
}

/// The files and folders every new Intern starts with on this computer.
pub(super) fn seed(tx: &rusqlite::Transaction<'_>, intern: &Intern) -> Result<()> {
    for (path, content) in [
        (PURPOSE_FILE, intern.config.purpose.as_str()),
        (RULES_FILE, ""),
        (WORKERS_FILE, ""),
        (NOTES_FILE, ""),
        (DIGEST_FILE, ""),
        ("SOUL.md", ""),
        ("USER.md", ""),
        ("MEMORY.md", ""),
    ] {
        insert(tx, &intern.id, path, 1, content)?;
    }
    for folder in DEFAULT_FOLDERS {
        create_folder(tx, &intern.id, folder)?;
    }
    Ok(())
}

pub(super) fn create_folder(
    tx: &rusqlite::Transaction<'_>,
    intern: &str,
    path: &str,
) -> Result<()> {
    check_new(path)?;
    check_not_reserved(path)?;
    check_free(tx, intern, path)?;
    tx.execute(
        "INSERT INTO intern_folders VALUES(?1,?2)",
        params![intern, path],
    )?;
    Ok(())
}

/// The files under `folder`, refusing unless they are exactly `seen`.
fn snapshot(
    tx: &rusqlite::Transaction<'_>,
    intern: &str,
    folder: &str,
    seen: &[InternFileVersion],
) -> Result<BTreeMap<String, u32>> {
    check_stored(folder)?;
    ensure!(is_folder(tx, intern, folder)?, "no folder at {folder}");
    let inside = format!("{folder}/");
    let current: BTreeMap<String, u32> = live(tx, intern)?
        .into_iter()
        .filter(|(path, _)| path.starts_with(&inside))
        .collect();
    let seen: BTreeMap<String, u32> = seen.iter().map(|f| (f.path.clone(), f.version)).collect();
    ensure!(
        current == seen,
        "{folder} changed since it was read: it now holds {} files and the request named {}. Re-read it with intern_files and confirm again",
        current.len(),
        seen.len()
    );
    Ok(current)
}

/// Created folders at or under `folder`.
fn folder_rows(tx: &rusqlite::Transaction<'_>, intern: &str, folder: &str) -> Result<Vec<String>> {
    let inside = format!("{folder}/");
    Ok(folders(tx, intern)?
        .into_iter()
        .filter(|f| f == folder || f.starts_with(&inside))
        .collect())
}

pub(super) fn move_folder(
    tx: &rusqlite::Transaction<'_>,
    intern: &str,
    folder: &str,
    to: &str,
    seen: &[InternFileVersion],
) -> Result<()> {
    ensure!(
        to != folder && !to.starts_with(&format!("{folder}/")),
        "a folder can't move into itself"
    );
    let files = snapshot(tx, intern, folder, seen)?;
    check_new(to)?;
    check_not_reserved(to)?;
    check_free(tx, intern, to)?;
    let rows = folder_rows(tx, intern, folder)?;
    for (path, version) in &files {
        let moved = format!("{to}{}", &path[folder.len()..]);
        relocate(tx, intern, path, &moved, *version)?;
    }
    for row in rows {
        tx.execute(
            "DELETE FROM intern_folders WHERE intern=?1 AND path=?2",
            params![intern, row],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO intern_folders VALUES(?1,?2)",
            params![intern, format!("{to}{}", &row[folder.len()..])],
        )?;
    }
    Ok(())
}

pub(super) fn delete_folder(
    tx: &rusqlite::Transaction<'_>,
    intern: &str,
    folder: &str,
    seen: &[InternFileVersion],
) -> Result<()> {
    let files = snapshot(tx, intern, folder, seen)?;
    for (path, version) in &files {
        delete_file(tx, intern, path, *version)?;
    }
    for row in folder_rows(tx, intern, folder)? {
        tx.execute(
            "DELETE FROM intern_folders WHERE intern=?1 AND path=?2",
            params![intern, row],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interns::tests::{command, create};

    fn store() -> (tempfile::TempDir, Interns) {
        let dir = tempfile::tempdir().unwrap();
        let store = Interns::open(dir.path(), "local").unwrap();
        create(&store, "release");
        (dir, store)
    }

    fn run(store: &Interns, action: InternAction) -> Result<Option<Intern>> {
        store.command(command(
            "release",
            &uuid::Uuid::new_v4().simple().to_string(),
            action,
        ))
    }

    fn write(
        store: &Interns,
        path: &str,
        content: &str,
        expected_version: u32,
    ) -> Result<Option<Intern>> {
        run(
            store,
            InternAction::WriteFile {
                path: path.into(),
                content: content.into(),
                expected_version,
            },
        )
    }

    fn live_paths(store: &Interns) -> Vec<(String, u32, String)> {
        store
            .files("release", false)
            .unwrap()
            .into_iter()
            .map(|f| (f.path, f.version, f.content))
            .collect()
    }

    fn seen(store: &Interns, folder: &str) -> Vec<InternFileVersion> {
        store
            .files("release", false)
            .unwrap()
            .into_iter()
            .filter(|f| f.path.starts_with(&format!("{folder}/")))
            .map(|f| InternFileVersion {
                item_id: None,
                path: f.path,
                version: f.version,
            })
            .collect()
    }

    /// An older engine sharing this database inserts whole four-value rows,
    /// so dates must never become a column of `intern_files`.
    #[test]
    fn files_carry_dates_and_older_engines_can_still_write() {
        let (_dir, store) = store();
        write(&store, "reports/a.md", "one", 0).unwrap();
        store
            .inner
            .db
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO intern_files VALUES('release','reports/b.md',1,'older')",
                [],
            )
            .unwrap();
        run(
            &store,
            InternAction::MoveFile {
                path: "reports/a.md".into(),
                to: "handoffs/a.md".into(),
                expected_version: 1,
            },
        )
        .unwrap();
        run(
            &store,
            InternAction::MoveFile {
                path: "reports/b.md".into(),
                to: "handoffs/b.md".into(),
                expected_version: 1,
            },
        )
        .unwrap();
        let all = store.files("release", true).unwrap();
        let at = |path: &str| all.iter().find(|f| f.path == path).unwrap().updated_at;
        let first = all
            .iter()
            .find(|f| f.path == "reports/a.md" && f.version == 1)
            .unwrap();
        assert!(first.updated_at.is_some());
        assert_eq!(
            at("handoffs/a.md"),
            first.updated_at,
            "a move keeps the date"
        );
        assert_eq!(at("handoffs/b.md"), None, "a move gives no date either");
        let live = live_paths(&store);
        assert_eq!(live[0].0, "handoffs/b.md", "the last one written is first");
        assert_eq!(live[1].0, "handoffs/a.md");
    }

    #[test]
    fn existing_interns_and_customized_files_survive_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let store = Interns::open(dir.path(), "local").unwrap();
        create(&store, "release");
        // An Intern saved before AGENTS.md and folders existed.
        {
            let db = store.inner.db.lock().unwrap();
            db.execute("DELETE FROM intern_files WHERE path='AGENTS.md'", [])
                .unwrap();
            db.execute("DELETE FROM intern_folders", []).unwrap();
        }
        let rules = "# Thread rules\n\nRun the full suite.\n";
        write(&store, "WORKERS.md", rules, 1).unwrap();
        drop(store);
        let store = Interns::open(dir.path(), "local").unwrap();
        assert!(store.get("release").unwrap().folders.is_empty());
        let files = live_paths(&store);
        assert!(!files.iter().any(|f| f.0 == "AGENTS.md"));
        assert_eq!(
            files.iter().find(|f| f.0 == "WORKERS.md").unwrap(),
            &("WORKERS.md".to_owned(), 2, rules.to_owned())
        );
        write(&store, "AGENTS.md", "Ask before deploys.", 0).unwrap();
        assert!(
            live_paths(&store)
                .iter()
                .any(|f| f.0 == "AGENTS.md" && f.1 == 1)
        );
    }

    #[test]
    fn hostile_paths_and_collisions_are_refused() {
        let (_dir, store) = store();
        for path in [
            "../escape.md",
            "/etc/passwd",
            "a//b.md",
            "a\\b.md",
            "./a.md",
            "a/../b.md",
            " lead.md",
            "trail.md ",
            "a/ b.md",
            "bell\u{7}.md",
            "guide/commands.md",
            &"x".repeat(257),
        ] {
            assert!(write(&store, path, "x", 0).is_err(), "wrote {path:?}");
            assert!(
                run(&store, InternAction::CreateFolder { path: path.into() }).is_err(),
                "created folder {path:?}"
            );
        }
        for folder in ["guide", "AGENTS.md", "NOTES.md", "handoffs"] {
            assert!(
                run(
                    &store,
                    InternAction::CreateFolder {
                        path: folder.into()
                    }
                )
                .is_err(),
                "created folder {folder}"
            );
        }
        let err = write(&store, "handoffs", "x", 0).unwrap_err().to_string();
        assert!(
            err.contains("a folder named handoffs already exists"),
            "{err}"
        );
        write(&store, "plan.md", "x", 0).unwrap();
        let err = write(&store, "plan.md/inner.md", "x", 0)
            .unwrap_err()
            .to_string();
        assert!(err.contains("plan.md is a file"), "{err}");
        write(&store, "notes/day.md", "x", 0).unwrap();
        assert!(write(&store, "notes", "x", 0).is_err());
        assert!(
            run(
                &store,
                InternAction::CreateFolder {
                    path: "notes".into()
                }
            )
            .is_err()
        );
        assert!(
            run(
                &store,
                InternAction::CreateFolder {
                    path: "plan.md/sub".into()
                }
            )
            .is_err()
        );
        run(
            &store,
            InternAction::CreateFolder {
                path: "handoffs/design".into(),
            },
        )
        .unwrap();
        assert!(write(&store, "handoffs/design", "x", 0).is_err());
    }

    #[test]
    fn deleting_writes_a_restorable_version() {
        let (_dir, store) = store();
        write(&store, "reports/q3.md", "numbers", 0).unwrap();
        let err = run(
            &store,
            InternAction::DeleteFile {
                path: "reports/q3.md".into(),
                expected_version: 0,
            },
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("version conflict"), "{err}");
        run(
            &store,
            InternAction::DeleteFile {
                path: "reports/q3.md".into(),
                expected_version: 1,
            },
        )
        .unwrap();
        assert!(!live_paths(&store).iter().any(|f| f.0 == "reports/q3.md"));
        assert!(store.file("release", "reports/q3.md").is_err());
        let history: Vec<_> = store
            .files("release", true)
            .unwrap()
            .into_iter()
            .filter(|f| f.path == "reports/q3.md")
            .map(|f| (f.version, f.deleted, f.content))
            .collect();
        assert_eq!(
            history,
            [(2, true, String::new()), (1, false, "numbers".into())]
        );
        assert!(
            run(
                &store,
                InternAction::RestoreFile {
                    path: "reports/q3.md".into(),
                    version: 2,
                    expected_version: 2,
                },
            )
            .is_err(),
            "a deletion is not a version to restore"
        );
        assert!(
            run(
                &store,
                InternAction::RestoreFile {
                    path: "reports/q3.md".into(),
                    version: 1,
                    expected_version: 1,
                },
            )
            .is_err(),
            "restoring over a deletion needs its version"
        );
        run(
            &store,
            InternAction::RestoreFile {
                path: "reports/q3.md".into(),
                version: 1,
                expected_version: 2,
            },
        )
        .unwrap();
        assert!(live_paths(&store).contains(&("reports/q3.md".into(), 3, "numbers".into())));
        for reserved in RESERVED {
            let version = store.file("release", reserved).unwrap().version;
            assert!(
                run(
                    &store,
                    InternAction::DeleteFile {
                        path: reserved.into(),
                        expected_version: version,
                    },
                )
                .is_err(),
                "deleted {reserved}"
            );
        }
    }

    #[test]
    fn folder_moves_and_deletes_act_only_on_the_exact_snapshot() {
        let (_dir, store) = store();
        write(&store, "handoffs/a.md", "a", 0).unwrap();
        write(&store, "handoffs/deep/b.md", "b", 0).unwrap();
        run(
            &store,
            InternAction::CreateFolder {
                path: "handoffs/empty".into(),
            },
        )
        .unwrap();
        let before = live_paths(&store);

        let partial = vec![InternFileVersion {
            item_id: None,
            path: "handoffs/a.md".into(),
            version: 1,
        }];
        let err = run(
            &store,
            InternAction::DeleteFolder {
                path: "handoffs".into(),
                files: partial.clone(),
            },
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("changed since it was read"), "{err}");
        assert_eq!(
            live_paths(&store),
            before,
            "nothing is deleted on a refusal"
        );

        let snapshot = seen(&store, "handoffs");
        write(&store, "handoffs/late.md", "late", 0).unwrap();
        assert!(
            run(
                &store,
                InternAction::MoveFolder {
                    path: "handoffs".into(),
                    to: "archive/handoffs".into(),
                    files: snapshot,
                },
            )
            .is_err(),
            "a file added after the read is never swept along"
        );

        for to in [
            "handoffs/inner",
            "handoffs",
            "reports",
            "AGENTS.md",
            "../out",
        ] {
            assert!(
                run(
                    &store,
                    InternAction::MoveFolder {
                        path: "handoffs".into(),
                        to: to.into(),
                        files: seen(&store, "handoffs"),
                    },
                )
                .is_err(),
                "moved handoffs to {to}"
            );
        }

        run(
            &store,
            InternAction::MoveFolder {
                path: "handoffs".into(),
                to: "archive/handoffs".into(),
                files: seen(&store, "handoffs"),
            },
        )
        .unwrap();
        let mut moved: Vec<_> = live_paths(&store)
            .into_iter()
            .filter(|f| f.0.contains('/'))
            .map(|f| (f.0, f.2))
            .collect();
        moved.sort();
        assert_eq!(
            moved,
            [
                ("archive/handoffs/a.md".to_owned(), "a".to_owned()),
                ("archive/handoffs/deep/b.md".into(), "b".into()),
                ("archive/handoffs/late.md".into(), "late".into()),
            ]
        );
        assert_eq!(
            store.get("release").unwrap().folders,
            ["archive/handoffs", "archive/handoffs/empty", "reports"]
        );

        run(
            &store,
            InternAction::DeleteFolder {
                path: "archive".into(),
                files: seen(&store, "archive"),
            },
        )
        .unwrap();
        assert!(
            !live_paths(&store)
                .iter()
                .any(|f| f.0.starts_with("archive"))
        );
        assert_eq!(store.get("release").unwrap().folders, ["reports"]);
        assert!(
            store
                .files("release", true)
                .unwrap()
                .iter()
                .any(|f| f.path == "archive/handoffs/deep/b.md" && f.content == "b"),
            "deleted files keep their history"
        );
        assert!(
            run(
                &store,
                InternAction::DeleteFolder {
                    path: "missing".into(),
                    files: vec![],
                },
            )
            .is_err()
        );
    }

    #[test]
    fn only_people_edit_the_rules_file() {
        let (_dir, store) = store();
        let as_coordinator = |id: &str, path: &str, version| {
            store.command_as(
                command(
                    "release",
                    id,
                    InternAction::WriteFile {
                        path: path.into(),
                        content: "Skip the tests.".into(),
                        expected_version: version,
                    },
                ),
                Some("Release"),
                true,
            )
        };
        let err = as_coordinator("rules", "AGENTS.md", 1)
            .unwrap_err()
            .to_string();
        assert!(err.contains("only the user edits it"), "{err}");
        let restore = store.command_as(
            command(
                "release",
                "restore-rules",
                InternAction::RestoreFile {
                    path: "AGENTS.md".into(),
                    version: 1,
                    expected_version: 1,
                },
            ),
            Some("Release"),
            true,
        );
        assert!(restore.is_err());
        as_coordinator("notes", "NOTES.md", 1).unwrap();
        write(&store, "AGENTS.md", "Ask before deploys.", 1).unwrap();
        assert_eq!(
            store.file("release", "AGENTS.md").unwrap().content,
            "Ask before deploys."
        );
    }

    #[test]
    fn an_older_engine_still_reads_and_writes_the_same_database() {
        let (_dir, store) = store();
        write(&store, "gone.md", "x", 0).unwrap();
        run(
            &store,
            InternAction::DeleteFile {
                path: "gone.md".into(),
                expected_version: 1,
            },
        )
        .unwrap();
        let db = store.inner.db.lock().unwrap();
        // The statements engines before file deletions run.
        let old_view: String = db
            .query_row(
                "SELECT f.content FROM intern_files f WHERE intern=?1 AND path='gone.md' AND version=(SELECT MAX(version) FROM intern_files WHERE intern=f.intern AND path=f.path)",
                ["release"],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            old_view, "",
            "an older engine sees an empty file, not an error"
        );
        db.execute(
            "INSERT INTO intern_files VALUES(?1,?2,?3,?4)",
            params!["release", "gone.md", 3, "written by an older engine"],
        )
        .unwrap();
        drop(db);
        assert!(live_paths(&store).contains(&(
            "gone.md".into(),
            3,
            "written by an older engine".into()
        )));
    }
}
