use super::*;
use zuse_protocol::AttentionTarget;

const V1: &str = "CREATE TABLE projection_projects(project_id TEXT,title TEXT,workspace_root TEXT,created_at TEXT,deleted_at TEXT);
CREATE TABLE projection_threads(thread_id TEXT,project_id TEXT,title TEXT,branch TEXT,worktree_path TEXT,created_at TEXT,updated_at TEXT,deleted_at TEXT,runtime_mode TEXT,interaction_mode TEXT,model_selection_json TEXT,archived_at TEXT,settled_override TEXT,snoozed_until TEXT,pinned_at TEXT);
CREATE TABLE projection_thread_messages(message_id TEXT,thread_id TEXT,role TEXT,text TEXT,created_at TEXT,attachments_json TEXT);
CREATE TABLE provider_session_runtime(thread_id TEXT,provider_name TEXT,resume_cursor_json TEXT,runtime_payload_json TEXT);";
const V2: &str = "CREATE TABLE orchestration_v2_projection_threads(thread_id TEXT,project_id TEXT,title TEXT,runtime_mode TEXT,interaction_mode TEXT,created_at TEXT,updated_at TEXT,archived_at TEXT,deleted_at TEXT,provider_instance_id TEXT,payload_json TEXT);
CREATE TABLE orchestration_v2_projection_runs(run_id TEXT,thread_id TEXT,ordinal INTEGER);
CREATE TABLE orchestration_v2_projection_turn_items(turn_item_id TEXT,thread_id TEXT,run_id TEXT,ordinal INTEGER,payload_json TEXT);
CREATE TABLE orchestration_v2_turn_item_positions(thread_id TEXT,turn_item_id TEXT,ordinal INTEGER);
CREATE TABLE orchestration_v2_projection_provider_threads(thread_id TEXT,owner_node_id TEXT,provider_session_id TEXT,updated_at TEXT,payload_json TEXT);
CREATE TABLE orchestration_v2_projection_provider_sessions(provider_session_id TEXT,payload_json TEXT);";

struct Fixture {
    temp: tempfile::TempDir,
    db: Connection,
    core: crate::EngineCore,
}
impl Fixture {
    fn new(file: &str, schema: &str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("userdata");
        std::fs::create_dir_all(source.join("attachments")).unwrap();
        std::fs::create_dir(temp.path().join("project")).unwrap();
        let db = Connection::open(source.join(file)).unwrap();
        db.execute_batch(schema).unwrap();
        let fixture = Self {
            core: crate::EngineCore::assemble(
                &temp.path().join("zuse"),
                std::sync::Arc::new(crate::HarnessRegistry::new()),
                HarnessId::ClaudeCode,
                None,
            )
            .unwrap(),
            temp,
            db,
        };
        fixture.sql(
            "INSERT INTO projection_projects VALUES('p','Project',?,'2026-01-01T00:00:00Z',NULL)",
            &[fixture.temp.path().join("project").to_str().unwrap()],
        );
        fixture
    }
    fn sql(&self, sql: &str, params: &[&str]) {
        self.db.execute(sql, params_from_iter(params)).unwrap();
    }
    fn source(&self) -> PathBuf {
        self.temp.path().join("userdata")
    }
    fn destination(&self) -> Destination {
        let root = self.temp.path().join("zuse");
        Destination {
            workspace: self.core.workspace.clone(),
            doc_host: self.core.doc_host.clone(),
            device_id: self.core.device_id.clone(),
            profile_root: root.join("workspaces/local/local"),
            device_root: root,
        }
    }
    fn thread(&self, id: &str, updated: DateTime<Utc>, payload: Value) {
        self.sql(
            "INSERT INTO orchestration_v2_projection_threads VALUES(?,'p',?,'full-access','default','2026-01-01T00:00:00Z',?,?,?,'codex',?)",
            &[id, id, &updated.to_rfc3339(), "", "", &payload.to_string()],
        );
        self.db
            .execute_batch(
                "UPDATE orchestration_v2_projection_threads SET archived_at=NULL,deleted_at=NULL WHERE archived_at='';",
            )
            .unwrap();
    }
    fn item(&self, thread: &str, run: i64, ordinal: i64, mut payload: Value) {
        let run_id = format!("{thread}:{run}");
        let key = format!("{run_id}:{ordinal}");
        payload["id"] = json!(key);
        self.db
            .execute(
                "INSERT INTO orchestration_v2_projection_runs SELECT ?1,?2,?3 WHERE NOT EXISTS (SELECT 1 FROM orchestration_v2_projection_runs WHERE run_id=?1)",
                rusqlite::params![run_id, thread, run],
            )
            .unwrap();
        self.db
            .execute(
                "INSERT INTO orchestration_v2_projection_turn_items VALUES(?,?,?,?,?)",
                rusqlite::params![key, thread, run_id, ordinal, payload.to_string()],
            )
            .unwrap();
    }
    fn import(&self) -> Report {
        import(&self.destination(), &self.source()).unwrap().0
    }
    fn row(&self, thread: &str) -> String {
        row_id(&self.destination(), "thread", thread)
    }
    fn chat(&self, thread: &str) -> Chat {
        self.find(thread)
            .unwrap_or_else(|| panic!("{thread} is missing"))
    }
    fn find(&self, thread: &str) -> Option<Chat> {
        self.core.workspace.chat(&self.row(thread)).unwrap()
    }
    fn entries(&self, thread: &str) -> Vec<SessionMessageEntry> {
        let handle = self.core.doc_host.open_local(&self.row(thread)).unwrap();
        handle.doc().read_entries().unwrap()
    }
    fn texts(&self, thread: &str) -> Vec<String> {
        self.entries(thread)
            .iter()
            .flat_map(|e| &e.parts)
            .filter_map(|p| match p {
                MessagePart::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }
    fn policy(&self, thread: &str) -> Option<AttentionPolicy> {
        self.core
            .workspace
            .attention_policy(&AttentionTarget::thread(self.row(thread)))
    }
}
fn user(text: &str) -> Value {
    json!({"type":"user_message","text":text,"startedAt":"2026-01-02T00:00:00Z","status":"completed"})
}
fn reply(text: &str) -> Value {
    json!({"type":"assistant_message","text":text,"startedAt":"2026-01-02T00:00:01Z","status":"completed"})
}

#[tokio::test]
async fn threads_keep_their_place_and_a_second_import_adds_only_new_ones() {
    let f = Fixture::new("statev2.sqlite", &format!("{V1}{V2}"));
    let (now, old) = (Utc::now(), Utc::now() - Duration::days(30));
    let until = now + Duration::days(2);
    f.thread("active", now, json!({}));
    f.thread(
        "settled",
        now,
        json!({"settledOverride":"settled","lastVisitedAt":"2020-01-01T00:00:00Z"}),
    );
    f.thread("snoozed", now, json!({"snoozedUntil":until.to_rfc3339()}));
    f.thread("quiet", old, json!({}));
    f.thread("kept", old, json!({"settledOverride":"active"}));
    f.thread("pinned", old, json!({"pinnedAt":old.to_rfc3339()}));
    f.thread("archived", now, json!({"settledOverride":"settled"}));
    f.thread("deleted", now, json!({}));
    f.thread(
        "worker",
        now,
        json!({"lineage":{"relationshipToParent":"subagent","parentThreadId":"active"}}),
    );
    f.thread(
        "side",
        now,
        json!({"lineage":{"sideChat":true,"parentThreadId":"active"}}),
    );
    f.sql(
        "UPDATE orchestration_v2_projection_threads SET archived_at='2026-01-02T00:00:00Z' WHERE thread_id='archived'",
        &[],
    );
    f.sql(
        "UPDATE orchestration_v2_projection_threads SET deleted_at='2026-01-02T00:00:00Z' WHERE thread_id='deleted'",
        &[],
    );
    let before = std::fs::read(f.source().join("statev2.sqlite")).unwrap();
    let status = count(&f.destination(), &f.source(), Run::Idle).unwrap();
    assert_eq!(
        (status.projects, status.threads, status.remaining),
        (1, 8, 8)
    );

    let report = f.import();
    assert_eq!(
        report,
        Report {
            threads: 8,
            settled: 2,
            snoozed: 1,
            archived: 1,
            ..Default::default()
        }
    );
    for thread in ["active", "kept", "pinned", "archived", "side"] {
        assert_eq!(f.policy(thread), None, "{thread}");
    }
    for thread in ["settled", "quiet"] {
        assert!(
            matches!(f.policy(thread), Some(AttentionPolicy::Settled { .. })),
            "{thread}"
        );
    }
    assert!(
        matches!(f.policy("snoozed"), Some(AttentionPolicy::Snoozed { until: at, .. }) if at == until)
    );
    let settled = f.chat("settled");
    assert_eq!(settled.last_seen_at, settled.last_message_at, "not unread");
    assert!(f.chat("archived").archived && !f.chat("active").archived);
    assert_eq!(f.chat("side").thread_id, Some(f.row("active")));
    assert!(f.find("deleted").is_none() && f.find("worker").is_none());
    assert_eq!(f.core.workspace.read_spaces().unwrap().len(), 1);

    // Changed or deleted in Zuse, then imported again with one new thread.
    f.core
        .workspace
        .rename_chat(&f.row("active"), "Mine now")
        .unwrap();
    f.core.workspace.delete_chat(&f.row("kept")).unwrap();
    f.core
        .workspace
        .reopen_attention(&AttentionTarget::thread(f.row("settled")));
    assert_eq!(
        std::fs::read(f.source().join("statev2.sqlite")).unwrap(),
        before,
        "T3 Code's own data is only read"
    );
    f.thread("new", now, json!({}));
    let status = count(&f.destination(), &f.source(), Run::Idle).unwrap();
    assert_eq!((status.threads, status.remaining), (9, 1));
    assert_eq!(f.import().threads, 1);
    assert_eq!(f.chat("active").title.as_deref(), Some("Mine now"));
    assert!(f.find("kept").is_none(), "deleted chats stay deleted");
    assert!(matches!(
        f.policy("settled"),
        Some(AttentionPolicy::Active { .. })
    ));
    assert!(
        !f.destination()
            .profile_root
            .join("t3-import/source.sqlite3")
            .exists()
    );
    f.core.shutdown().await;
}

#[tokio::test]
async fn a_conversation_keeps_its_tools_files_and_settings() {
    let f = Fixture::new("statev2.sqlite", &format!("{V1}{V2}"));
    std::fs::write(f.source().join("attachments/shot-1.png"), b"png").unwrap();
    std::fs::write(
        f.source().join("settings.json"),
        r#"{"providerInstances":{"work":{"driver":"claudeAgent"}}}"#,
    )
    .unwrap();
    f.thread(
        "t",
        Utc::now(),
        json!({"branch":"fix/it","modelSelection":{"instanceId":"work","model":"claude-opus-5-5",
            "options":[{"id":"effort","value":"high"}]}}),
    );
    let mut first = user("Look at this");
    first["attachments"] = json!([
        {"type":"image","id":"shot-1","name":"shot.png","mimeType":"image/png"},
        {"type":"image","id":"gone","name":"gone.png","mimeType":"image/png"}
    ]);
    f.item("t", 1, 1, first);
    f.item("t", 1, 2, json!({"type":"reasoning","text":"Hmm"}));
    f.item(
        "t",
        1,
        3,
        json!({"type":"command_execution","input":"cargo test","output":"boom","exitCode":1,"status":"completed"}),
    );
    f.item(
        "t",
        1,
        4,
        json!({"type":"file_change","fileName":"a.rs","diffStr":"@@ -1,2 +1,2 @@\n one\n-two\n+three\n","status":"completed"}),
    );
    f.item(
        "t",
        1,
        5,
        json!({"type":"user_input_request","questions":[{"id":"0","header":"Pick","question":"Which?","options":[{"label":"A"}]}],
            "questionAnswer":{"answers":{"0":"A"}}}),
    );
    let error = |message: &str| json!({"type":"error","failure":{"message":message}});
    f.item("t", 1, 6, error("dropped, then retried"));
    f.item("t", 1, 7, reply("Fixed"));
    f.item("t", 1, 8, json!({"type":"checkpoint","files":[]}));
    f.item("t", 2, 1, user("Thanks"));
    f.item("t", 2, 2, error("Usage limit"));
    assert_eq!(f.import().missing_attachments, 1);

    let chat = f.chat("t");
    assert_eq!(chat.branch.as_deref(), Some("fix/it"));
    let config = chat.config.unwrap();
    assert_eq!(config.harness, HarnessId::ClaudeCode);
    assert_eq!(config.model.as_deref(), Some("claude-opus-5-5"));
    assert_eq!(config.reasoning, Some(zuse_protocol::ReasoningLevel::High));
    assert_eq!(config.sandbox, SandboxLevel::DangerFullAccess);

    let entries = f.entries("t");
    assert_eq!(
        entries.iter().map(|e| e.role).collect::<Vec<_>>(),
        [
            MessageRole::User,
            MessageRole::Assistant,
            MessageRole::User,
            MessageRole::Assistant
        ]
    );
    assert!(
        matches!(&entries[0].parts[1], MessagePart::Image { path, .. } if std::fs::read(path).unwrap() == b"png")
    );
    let [
        MessagePart::Reasoning { .. },
        MessagePart::Tool {
            is_error: true,
            output_ref: Some(_),
            ..
        },
        MessagePart::Tool {
            is_error: false,
            diff_ref: Some(_),
            diff_stats: Some(stats),
            ..
        },
        MessagePart::Input {
            resolved: true,
            answers,
            ..
        },
        MessagePart::Text { text, .. },
    ] = entries[1].parts.as_slice()
    else {
        panic!("{:?}", entries[1].parts)
    };
    assert_eq!(stats.len(), 1);
    assert_eq!(answers[0].labels, ["A"]);
    assert_eq!(text, "Fixed");
    assert!(
        matches!(entries[3].parts.as_slice(), [MessagePart::Error { message, .. }] if message == "Usage limit")
    );
    f.core.shutdown().await;
}

#[tokio::test]
async fn a_fork_starts_with_the_conversation_it_was_cut_from() {
    let f = Fixture::new("statev2.sqlite", &format!("{V1}{V2}"));
    f.thread("parent", Utc::now(), json!({}));
    f.item("parent", 1, 1, user("one"));
    f.item("parent", 2, 1, user("two"));
    f.item("parent", 3, 1, user("three"));
    f.thread(
        "fork",
        Utc::now(),
        json!({"forkedFrom":{"type":"run","threadId":"parent","runId":"parent:2"},
            "lineage":{"relationshipToParent":"fork","parentThreadId":"parent"}}),
    );
    f.item("fork", 1, 1, user("instead"));
    f.import();
    assert_eq!(f.texts("fork"), ["one", "two", "instead"]);
    assert_eq!(f.texts("parent"), ["one", "two", "three"]);
    f.core.shutdown().await;
}

#[tokio::test]
async fn a_thread_deleted_before_its_receipt_was_saved_stays_deleted() {
    let f = Fixture::new("statev2.sqlite", &format!("{V1}{V2}"));
    f.thread("main", Utc::now(), json!({}));
    f.import();
    f.core.workspace.delete_chat(&f.row("main")).unwrap();
    std::fs::remove_file(f.destination().profile_root.join("t3-import/imported.json")).unwrap();
    // Its new side chat has no thread to be a tab of.
    f.thread(
        "side",
        Utc::now(),
        json!({"lineage":{"sideChat":true,"parentThreadId":"main"}}),
    );
    assert_eq!(f.import().threads, 1);
    assert!(f.find("main").is_none());
    assert_eq!(f.chat("side").thread_id, None);
    assert_eq!(
        count(&f.destination(), &f.source(), Run::Idle)
            .unwrap()
            .remaining,
        0
    );
    f.core.shutdown().await;
}

#[tokio::test]
async fn the_agents_own_session_goes_on_when_it_is_still_here() {
    let f = Fixture::new("statev2.sqlite", &format!("{V1}{V2}"));
    for id in ["here", "gone"] {
        f.thread(id, Utc::now(), json!({}));
        f.sql(
            "INSERT INTO orchestration_v2_projection_provider_threads VALUES(?,NULL,NULL,'2026-01-02T00:00:00Z',?)",
            &[id, &json!({"nativeThreadRef":{"driver":"codex","nativeId":format!("session-{id}")}}).to_string()],
        );
    }
    let sessions = [(HarnessId::Codex, "session-here".to_owned())].into();
    import_with(&f.destination(), &f.source(), &sessions).unwrap();
    let owner = |thread: &str, session: &str| {
        f.core
            .workspace
            .chat_harness_session_owner(&f.row(thread), session)
    };
    assert_eq!(owner("here", "session-here"), Some(HarnessId::Codex));
    assert_eq!(f.chat("gone").harness_session_id, None);
    f.core.shutdown().await;
}

#[tokio::test]
async fn conversations_not_yet_moved_to_the_newer_format_come_over_whole() {
    let f = Fixture::new("statev2.sqlite", &format!("{V1}{V2}"));
    f.thread("t", Utc::now(), json!({}));
    for (key, role, at) in [
        ("a", "user", 1),
        ("b", "assistant", 2),
        ("c", "assistant", 3),
    ] {
        f.sql(
            "INSERT INTO projection_thread_messages VALUES(?,'t',?,?,?,'[]')",
            &[key, role, key, &format!("2026-01-01T00:00:0{at}Z")],
        );
    }
    // T3 Code moves the newest message first, then the thread went on.
    let mut moved = reply("c");
    moved["id"] = json!(format!("{MOVED}c"));
    f.sql(
        "INSERT INTO orchestration_v2_projection_turn_items VALUES('x','t',NULL,3,?)",
        &[&moved.to_string()],
    );
    f.item("t", 1, 1, user("d"));
    f.import();
    assert_eq!(f.texts("t"), ["a", "b", "c", "d"]);
    f.core.shutdown().await;
}

#[tokio::test]
async fn the_older_format_alone_is_enough() {
    let f = Fixture::new("state.sqlite", V1);
    f.sql(
        "INSERT INTO projection_threads VALUES('t','p','Old one','main',NULL,'2026-01-01T00:00:00Z','2026-01-02T00:00:00Z',NULL,'approval-required','plan',?,NULL,'settled',NULL,NULL)",
        &[r#"{"instanceId":"codex","model":"gpt-6.1-sol"}"#],
    );
    f.sql(
        "INSERT INTO projection_thread_messages VALUES('m','t','user','Hello','2026-01-01T00:00:00Z',NULL)",
        &[],
    );
    let report = f.import();
    assert_eq!((report.threads, report.settled), (1, 1));
    let chat = f.chat("t");
    assert_eq!(chat.title.as_deref(), Some("Old one"));
    assert!(chat.config.unwrap().plan);
    assert!(chat.harness_session_id.is_none(), "no such Codex session");
    assert_eq!(f.texts("t"), ["Hello"]);
    f.core.shutdown().await;
}

/// The only test here that finds the data the way the engine does.
#[tokio::test]
async fn a_client_starts_the_import_and_follows_it() {
    use zuse_protocol::t3_import::{START, STATUS};
    let f = Fixture::new("statev2.sqlite", &format!("{V1}{V2}"));
    unsafe { std::env::set_var("T3CODE_HOME", f.temp.path()) };
    f.thread("t", Utc::now(), json!({}));
    f.item("t", 1, 1, user("Hello"));
    let client = zuse_rpc::memory_client(f.core.rpc_service());
    let ask = async |method: &str| -> Status {
        let reply = client.call(method, json!({})).await.unwrap();
        serde_json::from_value(reply).unwrap()
    };
    let before = ask(STATUS).await;
    assert_eq!((before.found, before.remaining), (true, 1));
    let mut status = ask(START).await;
    while matches!(status.run, Run::Running { .. }) {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        status = ask(STATUS).await;
    }
    assert!(matches!(&status.run, Run::Done { report } if report.threads == 1));
    assert_eq!((status.threads, status.remaining), (1, 0));
    assert_eq!(f.texts("t"), ["Hello"]);
    drop(client);
    f.core.shutdown().await;
}

#[test]
fn a_patch_becomes_both_sides_of_its_hunks() {
    assert_eq!(
        sides("--- a\n+++ b\n@@ -1 +1 @@\n same\n--- gone\n+new\n"),
        (Some("same\n-- gone\n".into()), "same\nnew\n".into())
    );
    assert_eq!(sides("@@ -0,0 +1 @@\n+new\n"), (None, "new\n".into()));
}

/// Reads real T3 Code data named by the environment; run by hand on a copy.
#[tokio::test]
#[ignore = "needs T3_IMPORT_SOURCE, a copy of a T3 Code userdata folder"]
async fn real_data() {
    let source = PathBuf::from(std::env::var_os("T3_IMPORT_SOURCE").unwrap());
    let f = Fixture::new("statev2.sqlite", V1);
    let started = std::time::Instant::now();
    let (report, _) = import(&f.destination(), &source).unwrap();
    println!("{report:?} in {:?}", started.elapsed());
    for chat in f.core.workspace.read_chats().unwrap() {
        let entries = f.core.doc_host.open_local(&chat.id).unwrap();
        let entries = entries.doc().read_entries().unwrap();
        println!(
            "{:?} {:?} resume={} messages={} parts={}",
            chat.config.map(|c| (c.harness, c.model)),
            chat.last_message_at,
            chat.harness_session_id.is_some(),
            entries.len(),
            entries.iter().map(|e| e.parts.len()).sum::<usize>(),
        );
    }
    f.core.shutdown().await;
}
