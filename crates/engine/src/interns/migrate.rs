//! One-time move of Intern state from its names before Zappers were renamed
//! Interns (and older Zots profiles): the `zappers` (or `zots`) profile folder
//! and the `zapper_*` (or `zot_*`) tables with their `zapper` (or `zot`)
//! columns. Every step checks before it acts, so it runs on each open and
//! resumes cleanly after a crash. Legacy, remove after one release.
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension};
use std::path::Path;

/// Tables before and after the rename (both `zapper_*` and older `zot_*`).
const TABLES: &[(&str, &str)] = &[
    ("zappers", "interns"),
    ("zapper_receipts", "intern_receipts"),
    ("zapper_pending_repairs", "intern_pending_repairs"),
    ("zapper_workers", "intern_workers"),
    ("zapper_files", "intern_files"),
    ("zapper_events", "intern_events"),
    ("zapper_outbox", "intern_outbox"),
    ("zapper_delivery", "intern_delivery"),
    ("zapper_notifications", "intern_notifications"),
    ("zapper_event_turns", "intern_event_turns"),
    ("zapper_turn_summaries", "intern_turn_summaries"),
    ("zapper_worker_context", "intern_worker_context"),
    ("zapper_binding_versions", "intern_binding_versions"),
    ("zapper_releases", "intern_releases"),
    ("zapper_worker_holds", "intern_worker_holds"),
    ("zapper_targets", "intern_targets"),
    ("zapper_introductions", "intern_introductions"),
    ("zapper_reactions", "intern_reactions"),
    ("zapper_memory_capture", "intern_memory_capture"),
    ("zapper_coordinator_turns", "intern_coordinator_turns"),
    ("zapper_queue", "intern_queue"),
    ("zapper_folders", "intern_folders"),
    ("zapper_file_deletions", "intern_file_deletions"),
    ("zapper_remote_threads", "intern_remote_threads"),
    ("zapper_remote_reports", "intern_remote_reports"),
    // Older pre-Zapper tables.
    ("zots", "interns"),
    ("zot_receipts", "intern_receipts"),
    ("zot_workers", "intern_workers"),
    ("zot_files", "intern_files"),
    ("zot_events", "intern_events"),
    ("zot_outbox", "intern_outbox"),
    ("zot_delivery", "intern_delivery"),
    ("zot_notifications", "intern_notifications"),
    ("zot_turn_summaries", "intern_turn_summaries"),
    ("zot_worker_context", "intern_worker_context"),
    ("zot_binding_versions", "intern_binding_versions"),
    ("zot_releases", "intern_releases"),
    ("zot_worker_holds", "intern_worker_holds"),
    ("zot_targets", "intern_targets"),
    ("zot_coordinator_turns", "intern_coordinator_turns"),
    ("zot_queue", "intern_queue"),
];
const LEGACY_COLUMNS: &[&str] = &["zapper", "zot"];

/// Copy the state database and control token from `legacy` into `root`.
/// Per-Intern folders stay where they are (see `Interns::workspace`).
pub(super) fn move_state(legacy: &Path, root: &Path) -> Result<()> {
    let token = root.join("control-token");
    let old_token = legacy.join("control-token");
    if !token.exists() && old_token.exists() {
        std::fs::copy(&old_token, &token)?;
    }
    let db = root.join("state.sqlite");
    let old_db = legacy.join("state.sqlite");
    if db.exists() || !old_db.exists() {
        return Ok(());
    }
    // A consistent copy that includes whatever the old WAL still holds,
    // published by an atomic rename: a crash leaves no database or all of it.
    let staged = root.join("state.sqlite.migrating");
    let _ = std::fs::remove_file(&staged);
    // Read-only, so closing it never checkpoints or rewrites the old files.
    Connection::open_with_flags(&old_db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?
        .execute("VACUUM INTO ?1", [staged.to_string_lossy()])?;
    {
        let copy = Connection::open(&staged)?;
        let check: String = copy.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
        ensure!(
            check == "ok",
            "migrated Intern state failed its check: {check}"
        );
    }
    std::fs::File::open(&staged)?.sync_all()?;
    std::fs::rename(&staged, &db)?;
    #[cfg(unix)]
    if let Ok(dir) = std::fs::File::open(root) {
        let _ = dir.sync_all();
    }
    // The old database, WAL and token are kept for downgrade; they go with the legacy module.
    Ok(())
}

/// Rename pre-rename tables and their `zapper`/`zot` column, in one transaction.
/// A table that already exists under its new name is left as it is.
pub(super) fn rename_tables(db: &mut Connection) -> Result<()> {
    let tx = db.transaction()?;
    let exists = |table: &str| -> rusqlite::Result<bool> {
        tx.query_row(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1",
            [table],
            |_| Ok(()),
        )
        .optional()
        .map(|row| row.is_some())
    };
    let has_column = |table: &str, col: &str| -> rusqlite::Result<bool> {
        tx.query_row(
            "SELECT 1 FROM pragma_table_info(?1) WHERE name=?2",
            [table, col],
            |_| Ok(()),
        )
        .optional()
        .map(|row| row.is_some())
    };
    for (old, new) in TABLES {
        if exists(old)? && !exists(new)? {
            tx.execute_batch(&format!("ALTER TABLE {old} RENAME TO {new}"))?;
        }
        for col in LEGACY_COLUMNS {
            if has_column(new, col)? && !has_column(new, "intern")? {
                tx.execute_batch(&format!("ALTER TABLE {new} RENAME COLUMN {col} TO intern"))?;
            }
        }
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{Interns, tests::config};
    use zuse_protocol::interns::*;

    /// The schema every engine before the rename created, verbatim.
    const PRE_RENAME_SCHEMA: &str = "PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;
        CREATE TABLE zappers(id TEXT PRIMARY KEY, state TEXT NOT NULL);
        CREATE TABLE zapper_receipts(id TEXT PRIMARY KEY, input TEXT NOT NULL, result TEXT NOT NULL);
        CREATE TABLE zapper_workers(chat TEXT NOT NULL, device TEXT NOT NULL, zapper TEXT NOT NULL,
            PRIMARY KEY(device,chat));
        CREATE TABLE zapper_files(zapper TEXT NOT NULL, path TEXT NOT NULL, version INTEGER NOT NULL,
            content TEXT NOT NULL, PRIMARY KEY(zapper,path,version));
        CREATE TABLE zapper_events(id TEXT PRIMARY KEY, zapper TEXT NOT NULL, worker TEXT NOT NULL,
            kind TEXT NOT NULL, summary TEXT NOT NULL, acknowledged INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE zapper_outbox(id TEXT PRIMARY KEY, zapper TEXT NOT NULL, chat TEXT NOT NULL,
            action TEXT NOT NULL, phase TEXT NOT NULL DEFAULT 'pending', error TEXT);
        CREATE TABLE zapper_delivery(id TEXT PRIMARY KEY, baseline TEXT, sent_at INTEGER NOT NULL);
        CREATE TABLE zapper_notifications(id TEXT PRIMARY KEY);
        CREATE TABLE zapper_turn_summaries(id TEXT PRIMARY KEY, summary TEXT NOT NULL);
        CREATE TABLE zapper_worker_context(chat TEXT PRIMARY KEY, home TEXT NOT NULL, zapper TEXT NOT NULL, revision INTEGER NOT NULL, instructions TEXT NOT NULL);
        CREATE TABLE zapper_binding_versions(chat TEXT NOT NULL, home TEXT NOT NULL, zapper TEXT NOT NULL, revision INTEGER NOT NULL, PRIMARY KEY(chat,home,zapper));
        CREATE TABLE zapper_releases(chat TEXT NOT NULL, device TEXT NOT NULL, zapper TEXT NOT NULL, revision INTEGER NOT NULL, PRIMARY KEY(chat,device,zapper));
        CREATE TABLE zapper_worker_holds(zapper TEXT NOT NULL, chat TEXT NOT NULL, reason TEXT NOT NULL, PRIMARY KEY(zapper,chat));
        CREATE TABLE zapper_targets(zapper TEXT NOT NULL, target TEXT NOT NULL, revision INTEGER NOT NULL, PRIMARY KEY(zapper,target));
        CREATE TABLE zapper_coordinator_turns(chat TEXT PRIMARY KEY, zapper TEXT NOT NULL, ledger TEXT NOT NULL);
        CREATE TABLE zapper_queue(id TEXT PRIMARY KEY);
        ALTER TABLE zapper_worker_holds ADD COLUMN stamped INTEGER NOT NULL DEFAULT 0;
        ALTER TABLE zapper_worker_holds ADD COLUMN turn TEXT;";

    fn saved_intern() -> Intern {
        Intern {
            id: "release".into(),
            revision: 4,
            activity_revision: 0,
            config: config(),
            status: InternStatus::Active,
            coordinator_chat_id: "zapper-release-3".into(),
            previous_coordinator_chats: vec!["zapper-release-0".into()],
            workers: vec![InternWorker {
                chat_id: "zapper-worker-delegate-1".into(),
                device_id: "local".into(),
                space_id: "repo".into(),
                objective: "Fix the build".into(),
                followups: 1,
                queue_position: None,
            }],
            decisions: vec![],
            issues: vec![],
            folders: vec![],
            folder_ids: None,
        }
    }

    /// A profile as an engine from before the rename left it: `zappers/` with
    /// its token, a coordinator folder, and a database whose last writes are
    /// still only in the WAL (the engine stopped without checkpointing).
    fn pre_rename_profile(profile: &std::path::Path) -> (String, String) {
        let legacy = profile.join("zappers");
        std::fs::create_dir_all(legacy.join("release")).unwrap();
        std::fs::write(legacy.join("release/notes.txt"), "kept").unwrap();
        let token = "ab".repeat(32);
        std::fs::write(legacy.join("control-token"), &token).unwrap();
        let intern = saved_intern();
        let retried = super::super::tests::command(
            "release",
            "configure-1",
            InternAction::Configure { config: config() },
        );
        let legacy_input = serde_json::to_string(&retried)
            .unwrap()
            .replace("\"internId\"", "\"zapperId\"");
        assert!(legacy_input.contains("\"zapperId\":\"release\""));
        let db = rusqlite::Connection::open(legacy.join("state.sqlite")).unwrap();
        db.execute_batch(PRE_RENAME_SCHEMA).unwrap();
        let state = serde_json::to_string(&intern).unwrap();
        db.execute("INSERT INTO zappers VALUES('release',?1)", [&state])
            .unwrap();
        db.execute(
            "INSERT INTO zapper_receipts VALUES('configure-1',?1,?2)",
            [
                &legacy_input,
                &serde_json::to_string(&Some(&intern)).unwrap(),
            ],
        )
        .unwrap();
        db.execute(
            "INSERT INTO zapper_workers VALUES('zapper-worker-delegate-1','local','release')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO zapper_files VALUES('release','notes.md',2,'Ship on Friday')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO zapper_events(id,zapper,worker,kind,summary) VALUES('e1','release','zapper-worker-delegate-1','report','Status: done')",
            [],
        )
        .unwrap();
        db.execute(
            "INSERT INTO zapper_worker_holds(zapper,chat,reason) VALUES('release','zapper-worker-delegate-1','user: Stopped')",
            [],
        )
        .unwrap();
        // Skip the checkpoint a clean close would run.
        std::mem::forget(db);
        assert!(legacy.join("state.sqlite-wal").metadata().unwrap().len() > 0);
        (token, legacy_input)
    }

    #[test]
    fn pre_rename_state_loads_unchanged_and_migration_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path();
        let (token, _) = pre_rename_profile(profile);

        for _ in 0..2 {
            let store = Interns::open(profile, "local").unwrap();
            // The Intern, its chat ids, workers, files and events, as saved.
            let intern = store.get("release").unwrap();
            assert_eq!(intern.coordinator_chat_id, "zapper-release-3");
            assert_eq!(intern.previous_coordinator_chats, ["zapper-release-0"]);
            assert_eq!(intern.workers, saved_intern().workers);
            assert_eq!(store.list().unwrap().len(), 1);
            let files = store.files("release", true).unwrap();
            assert!(
                files.iter().any(|f| f.path == "notes.md"
                    && f.version == 2
                    && f.content == "Ship on Friday")
            );
            let events = store.events("release").unwrap();
            assert_eq!(events.len(), 1);
            assert_eq!(events[0].intern_id, "release");
            assert_eq!(events[0].worker_chat_id, "zapper-worker-delegate-1");
            assert_eq!(
                store.coordinator("zapper-release-3").unwrap().map(|z| z.id),
                Some("release".into())
            );
            // A command retried across the upgrade still matches its receipt.
            let retried = super::super::tests::command(
                "release",
                "configure-1",
                InternAction::Configure { config: config() },
            );
            assert!(store.receipt(&retried).unwrap().is_some());
            assert_eq!(store.command(retried).unwrap().unwrap().revision, 4);
            // Tools keep their token; the coordinator keeps its folder.
            assert!(store.authorize(&token));
            assert_eq!(
                store.workspace("release").unwrap(),
                profile.join("zappers/release")
            );
            assert!(profile.join("zappers/release/notes.txt").exists());
            drop(store);
        }
        // An older build still opens its pre-upgrade state: database, WAL
        // and token are untouched.
        assert!(
            profile
                .join("zappers/state.sqlite-wal")
                .metadata()
                .unwrap()
                .len()
                > 0
        );
        assert_eq!(
            std::fs::read_to_string(profile.join("zappers/control-token")).unwrap(),
            token
        );
        let old = rusqlite::Connection::open(profile.join("zappers/state.sqlite")).unwrap();
        let state: String = old
            .query_row("SELECT state FROM zappers WHERE id='release'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Intern>(&state).unwrap(),
            saved_intern()
        );
        let counts: (i64, i64, i64) = old
            .query_row(
                "SELECT (SELECT COUNT(*) FROM zapper_files WHERE zapper='release'),
                        (SELECT COUNT(*) FROM zapper_events WHERE zapper='release'),
                        (SELECT COUNT(*) FROM zapper_receipts)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(counts, (1, 1, 1));
        drop(old);

        assert!(profile.join("interns/state.sqlite").exists());
        let db = rusqlite::Connection::open(profile.join("interns/state.sqlite")).unwrap();
        let tables: Vec<String> = db
            .prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        for (old, new) in super::TABLES {
            assert!(!tables.iter().any(|t| t == old), "{old} survived");
            if old.starts_with("zapper") {
                assert!(tables.iter().any(|t| t == new), "{new} missing");
                for col in super::LEGACY_COLUMNS {
                    let legacy_columns: i64 = db
                        .query_row(
                            "SELECT COUNT(*) FROM pragma_table_info(?1) WHERE name=?2",
                            [*new, *col],
                            |r| r.get(0),
                        )
                        .unwrap();
                    assert_eq!(legacy_columns, 0, "{new}.{col}");
                }
            }
        }
    }
}
