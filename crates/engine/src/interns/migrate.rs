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
    (
        "zapper_file_migration_journal",
        "intern_file_migration_journal",
    ),
    // Recovery copies `use_remote_files` keeps of the local files tables.
    (
        "zapper_files_cutover_recovery",
        "intern_files_cutover_recovery",
    ),
    (
        "zapper_file_deletions_cutover_recovery",
        "intern_file_deletions_cutover_recovery",
    ),
    (
        "zapper_folders_cutover_recovery",
        "intern_folders_cutover_recovery",
    ),
    (
        "zapper_file_migration_journal_cutover_recovery",
        "intern_file_migration_journal_cutover_recovery",
    ),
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
/// Indexes engines before the rename created; their tables now carry the
/// same index under its new name (see `Interns::open`).
const LEGACY_INDEXES: &[&str] = &[
    "idx_zapper_events_zapper",
    "idx_zapper_outbox_phase",
    "idx_zapper_outbox_zapper_chat_phase",
];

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
    for index in LEGACY_INDEXES {
        tx.execute_batch(&format!("DROP INDEX IF EXISTS {index}"))?;
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{Interns, tests::config};
    use zuse_protocol::interns::*;

    /// The schema v0.28.6, the last engine before the rename, created,
    /// verbatim: `Interns::open`, `files::create_tables`,
    /// `remote_threads::create_tables`, the Drive move's journal and the
    /// recovery copies `use_remote_files` keeps (`git show
    /// v0.28.6:crates/engine/src/zappers.rs` and its modules).
    const PRE_RENAME_SCHEMA: &str = "PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;
        CREATE TABLE IF NOT EXISTS zappers(id TEXT PRIMARY KEY, state TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS zapper_receipts(id TEXT PRIMARY KEY, input TEXT NOT NULL, result TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS zapper_pending_repairs(id TEXT PRIMARY KEY,zapper TEXT NOT NULL,apply_model INTEGER NOT NULL,expected_config TEXT);
        CREATE TABLE IF NOT EXISTS zapper_workers(chat TEXT NOT NULL, device TEXT NOT NULL, zapper TEXT NOT NULL,
            PRIMARY KEY(device,chat));
        CREATE TABLE IF NOT EXISTS zapper_files(zapper TEXT NOT NULL, path TEXT NOT NULL, version INTEGER NOT NULL,
            content TEXT NOT NULL, PRIMARY KEY(zapper,path,version));
        CREATE TABLE IF NOT EXISTS zapper_events(id TEXT PRIMARY KEY, zapper TEXT NOT NULL, worker TEXT NOT NULL,
            kind TEXT NOT NULL, summary TEXT NOT NULL, acknowledged INTEGER NOT NULL DEFAULT 0);
        CREATE TABLE IF NOT EXISTS zapper_outbox(id TEXT PRIMARY KEY, zapper TEXT NOT NULL, chat TEXT NOT NULL,
            action TEXT NOT NULL, phase TEXT NOT NULL DEFAULT 'pending', error TEXT);
        CREATE TABLE IF NOT EXISTS zapper_delivery(id TEXT PRIMARY KEY, baseline TEXT, sent_at INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS zapper_notifications(id TEXT PRIMARY KEY);
        CREATE TABLE IF NOT EXISTS zapper_event_turns(event TEXT PRIMARY KEY, chat TEXT NOT NULL, message TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS zapper_turn_summaries(id TEXT PRIMARY KEY, summary TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS zapper_worker_context(chat TEXT PRIMARY KEY, home TEXT NOT NULL, zapper TEXT NOT NULL, revision INTEGER NOT NULL, instructions TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS zapper_binding_versions(chat TEXT NOT NULL, home TEXT NOT NULL, zapper TEXT NOT NULL, revision INTEGER NOT NULL, PRIMARY KEY(chat,home,zapper));
        CREATE TABLE IF NOT EXISTS zapper_releases(chat TEXT NOT NULL, device TEXT NOT NULL, zapper TEXT NOT NULL, revision INTEGER NOT NULL, PRIMARY KEY(chat,device,zapper));
        CREATE TABLE IF NOT EXISTS zapper_worker_holds(zapper TEXT NOT NULL, chat TEXT NOT NULL, reason TEXT NOT NULL, PRIMARY KEY(zapper,chat));
        CREATE TABLE IF NOT EXISTS zapper_targets(zapper TEXT NOT NULL, target TEXT NOT NULL, revision INTEGER NOT NULL, PRIMARY KEY(zapper,target));
        CREATE TABLE IF NOT EXISTS zapper_introductions(chat TEXT PRIMARY KEY, zapper TEXT NOT NULL, question TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS zapper_reactions(
            zapper TEXT NOT NULL, chat TEXT NOT NULL, entry TEXT NOT NULL,
            emoji TEXT NOT NULL, excerpt TEXT NOT NULL, on_reply INTEGER NOT NULL,
            PRIMARY KEY(chat,entry));
        CREATE TABLE IF NOT EXISTS zapper_memory_capture(zapper TEXT PRIMARY KEY, seen INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS zapper_coordinator_turns(chat TEXT PRIMARY KEY, zapper TEXT NOT NULL, ledger TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS zapper_queue(id TEXT PRIMARY KEY);
        CREATE INDEX IF NOT EXISTS idx_zapper_events_zapper ON zapper_events(zapper);
        CREATE INDEX IF NOT EXISTS idx_zapper_outbox_phase ON zapper_outbox(phase);
        CREATE INDEX IF NOT EXISTS idx_zapper_outbox_zapper_chat_phase ON zapper_outbox(zapper, chat, phase);
        CREATE TABLE IF NOT EXISTS zapper_folders(zapper TEXT NOT NULL, path TEXT NOT NULL,
            PRIMARY KEY(zapper,path));
        CREATE TABLE IF NOT EXISTS zapper_file_deletions(zapper TEXT NOT NULL, path TEXT NOT NULL,
            version INTEGER NOT NULL, PRIMARY KEY(zapper,path,version));
        CREATE TABLE IF NOT EXISTS zapper_remote_threads(chat TEXT PRIMARY KEY, zapper TEXT NOT NULL, workspace TEXT NOT NULL, session TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS zapper_remote_reports(id TEXT PRIMARY KEY,zapper TEXT NOT NULL,sender TEXT NOT NULL,body TEXT NOT NULL);
        ALTER TABLE zapper_worker_holds ADD COLUMN stamped INTEGER NOT NULL DEFAULT 0;
        ALTER TABLE zapper_worker_holds ADD COLUMN turn TEXT;
        CREATE TABLE IF NOT EXISTS zapper_file_migration_journal(zapper TEXT NOT NULL,path TEXT NOT NULL,state TEXT NOT NULL,PRIMARY KEY(zapper,path));
        CREATE TABLE IF NOT EXISTS zapper_files_cutover_recovery AS
            SELECT '' AS generation, * FROM zapper_files WHERE 0;
        CREATE TABLE IF NOT EXISTS zapper_file_deletions_cutover_recovery AS
            SELECT '' AS generation, * FROM zapper_file_deletions WHERE 0;
        CREATE TABLE IF NOT EXISTS zapper_folders_cutover_recovery AS
            SELECT '' AS generation, * FROM zapper_folders WHERE 0;
        CREATE TABLE IF NOT EXISTS zapper_file_migration_journal_cutover_recovery AS
            SELECT '' AS generation, * FROM zapper_file_migration_journal WHERE 0;";

    /// A row in every pre-rename table the schema above has, beyond the ones
    /// `pre_rename_profile` adds with the code paths that read them.
    const PRE_RENAME_ROWS: &str = "
        INSERT INTO zapper_pending_repairs VALUES('repair-1','release',1,NULL);
        INSERT INTO zapper_outbox VALUES('out-1','release','zapper-release-3','{}','sent',NULL);
        INSERT INTO zapper_delivery VALUES('delivery-1',NULL,1);
        INSERT INTO zapper_notifications VALUES('notice-1');
        INSERT INTO zapper_event_turns VALUES('e1','zapper-release-3','message-1');
        INSERT INTO zapper_turn_summaries VALUES('turn-1','Shipped the fix');
        INSERT INTO zapper_worker_context VALUES('zapper-worker-delegate-1','local','release',4,'Fix the build');
        INSERT INTO zapper_binding_versions VALUES('zapper-worker-delegate-1','local','release',4);
        INSERT INTO zapper_releases VALUES('zapper-worker-old-1','phone','release',3);
        INSERT INTO zapper_worker_holds(zapper,chat,reason) VALUES('release','zapper-worker-paused-1','zapper: Stopped by the Zapper');
        INSERT INTO zapper_targets VALUES('release','',4);
        INSERT INTO zapper_introductions VALUES('zapper-release-3','release','What should I look at first?');
        INSERT INTO zapper_reactions VALUES('release','zapper-release-3','entry-1','🎉','Shipped',0);
        INSERT INTO zapper_memory_capture VALUES('release',7);
        INSERT INTO zapper_coordinator_turns VALUES('zapper-release-3','release','{}');
        INSERT INTO zapper_queue VALUES('queued-1');
        INSERT INTO zapper_folders VALUES('release','reports');
        INSERT INTO zapper_file_deletions VALUES('release','old.md',1);
        INSERT INTO zapper_remote_threads VALUES('zapper-worker-remote-1','release','ws-1','session-1');
        INSERT INTO zapper_remote_reports VALUES('report-1','release','zapper-worker-remote-1','Status: done');
        INSERT INTO zapper_file_migration_journal VALUES('release','notes.md','{}');
        INSERT INTO zapper_files_cutover_recovery VALUES('gen-1','release','notes.md',1,'Ship on Thursday');
        INSERT INTO zapper_file_deletions_cutover_recovery VALUES('gen-1','release','old.md',1);
        INSERT INTO zapper_folders_cutover_recovery VALUES('gen-1','release','reports');
        INSERT INTO zapper_file_migration_journal_cutover_recovery VALUES('gen-1','release','notes.md','{}');";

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
            lead: None,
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
        db.execute_batch(PRE_RENAME_ROWS).unwrap();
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
        drop(db);
        migrated_like_v0_28_6(profile);
    }

    /// Columns of `table`, in order.
    fn columns(db: &rusqlite::Connection, table: &str) -> Vec<String> {
        db.prepare("SELECT name FROM pragma_table_info(?1) ORDER BY cid")
            .unwrap()
            .query_map([table], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn names(db: &rusqlite::Connection, kind: &str) -> Vec<String> {
        db.prepare("SELECT name FROM sqlite_master WHERE type=?1 AND name NOT LIKE 'sqlite_%'")
            .unwrap()
            .query_map([kind], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    fn rows(db: &rusqlite::Connection, table: &str) -> Vec<Vec<rusqlite::types::Value>> {
        let mut stmt = db
            .prepare(&format!("SELECT * FROM {table} ORDER BY rowid"))
            .unwrap();
        let n = stmt.column_count();
        stmt.query_map([], |r| (0..n).map(|i| r.get(i)).collect())
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// Every row of every v0.28.6 table is in its new table, under the
    /// columns the current code creates and reads, and nothing the current
    /// schema has is missing.
    fn migrated_like_v0_28_6(profile: &std::path::Path) {
        let old = rusqlite::Connection::open_with_flags(
            profile.join("zappers/state.sqlite"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        let db = rusqlite::Connection::open(profile.join("interns/state.sqlite")).unwrap();
        let old_tables = names(&old, "table");
        for table in &old_tables {
            let (_, new) = super::TABLES
                .iter()
                .find(|(from, _)| from == table)
                .unwrap_or_else(|| panic!("{table} has no new name"));
            let renamed: Vec<String> = columns(&old, table)
                .into_iter()
                .map(|c| if c == "zapper" { "intern".into() } else { c })
                .collect();
            assert_eq!(columns(&db, new), renamed, "{new}");
            let before = rows(&old, table);
            assert!(!before.is_empty(), "the fixture fills {table}");
            assert_eq!(rows(&db, new), before, "{new}");
        }
        // The tables and indexes a fresh engine creates exist with the same
        // columns; the old indexes are gone.
        let fresh_profile = tempfile::tempdir().unwrap();
        drop(Interns::open(fresh_profile.path(), "local").unwrap());
        let fresh =
            rusqlite::Connection::open(fresh_profile.path().join("interns/state.sqlite")).unwrap();
        for table in names(&fresh, "table") {
            assert_eq!(columns(&db, &table), columns(&fresh, &table), "{table}");
        }
        let indexes = names(&db, "index");
        for index in names(&fresh, "index") {
            assert!(indexes.contains(&index), "{index} missing");
        }
        assert!(!indexes.iter().any(|i| i.contains("zapper")), "{indexes:?}");
        drop(db);

        // What the current code reads from those tables.
        let store = Interns::open(profile, "local").unwrap();
        let db = store.inner.db.lock().unwrap();
        let hold: String = db
            .query_row(
                "SELECT reason FROM intern_worker_holds WHERE intern=?1 AND chat=?2",
                ["release", "zapper-worker-paused-1"],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            super::super::HoldSource::of(&hold),
            super::super::HoldSource::Intern,
            "a hold the Intern placed stays the Intern's to lift"
        );
        let (home, intern): (String, String) = db
            .query_row(
                "SELECT home,intern FROM intern_worker_context WHERE chat=?1",
                ["zapper-worker-delegate-1"],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((home.as_str(), intern.as_str()), ("local", "release"));
        let question: String = db
            .query_row(
                "SELECT question FROM intern_introductions WHERE chat=?1",
                ["zapper-release-3"],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(question, "What should I look at first?");
        let journal: Vec<(String, String)> = db
            .prepare("SELECT path,state FROM intern_file_migration_journal WHERE intern=?1")
            .unwrap()
            .query_map(["release"], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(journal, [("notes.md".to_owned(), "{}".to_owned())]);
        let (seen, remote): (i64, String) = db
            .query_row(
                "SELECT (SELECT seen FROM intern_memory_capture WHERE intern='release'),
                        (SELECT t.workspace FROM intern_remote_threads t JOIN interns z ON z.id=t.intern
                         WHERE t.chat='zapper-worker-remote-1')",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((seen, remote.as_str()), (7, "ws-1"));
        // Forgetting the Intern's cutover copies reaches the renamed tables.
        let tx = db.unchecked_transaction().unwrap();
        Interns::forget_cutover_recovery(&tx, "release").unwrap();
        let left: i64 = tx
            .query_row(
                "SELECT (SELECT COUNT(*) FROM intern_files_cutover_recovery)
                      + (SELECT COUNT(*) FROM intern_file_migration_journal)",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(left, 0);
    }

    /// A profile that went from Zots to Zappers keeps older Interns' own
    /// folders in `zots/` and the state in `zappers/`; both stay reachable.
    #[test]
    fn coordinator_folders_in_either_legacy_folder_stay_in_use() {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path();
        pre_rename_profile(profile);
        std::fs::create_dir_all(profile.join("zots/older")).unwrap();
        let store = Interns::open(profile, "local").unwrap();
        assert_eq!(
            store.workspace("release").unwrap(),
            profile.join("zappers/release")
        );
        assert_eq!(
            store.workspace("older").unwrap(),
            profile.join("zots/older")
        );
        assert_eq!(store.workspace("new").unwrap(), profile.join("interns/new"));
        store.publish_discovery(1).unwrap();
        for folder in ["interns", "zappers", "zots"] {
            assert!(
                profile.join(folder).join("control.json").exists(),
                "{folder}"
            );
        }
    }
}
