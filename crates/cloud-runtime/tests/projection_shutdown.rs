#![cfg(feature = "engine")]

use axum::{Json, Router, extract::State, http::StatusCode, routing::post};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::Path,
    sync::{Arc, Mutex},
};
use zuse_cloud_projection::{Cursor, Head, TranscriptKey, Upload};
use zuse_cloud_runtime::{Authority, projection::Publisher};
use zuse_engine::{EngineCore, EngineProfile, HarnessRegistry};
use zuse_protocol::{HarnessId, cloud::CloudRuntimeBootstrap, methods};
use zuse_rpc::RpcService;

#[derive(Default)]
struct Published {
    references: HashSet<String>,
    order: Vec<String>,
    rejected_chunks: usize,
}
#[derive(Clone)]
struct Server {
    key: String,
    published: Arc<Mutex<Published>>,
}
async fn head(State(server): State<Server>, Json(upload): Json<Upload>) -> Json<Value> {
    let head: Head = TranscriptKey::parse(&server.key)
        .unwrap()
        .open(
            "task",
            &upload.session_id,
            &upload.cursor,
            upload.before_sequence,
            &upload.ciphertext,
        )
        .unwrap();
    let mut state = server.published.lock().unwrap();
    state.order.push(format!("head:{}", upload.cursor.version));
    let zuse_doc::TranscriptFrame::Reset { reset } = head.transcript.frame else {
        panic!("complete head required");
    };
    for entry in reset.iter() {
        for part in serde_json::to_value(entry).unwrap()["parts"]
            .as_array()
            .unwrap()
        {
            if part["kind"] == "tool" && part["resolved"] == true {
                for field in ["outputRef", "diffRef"] {
                    if let Some(reference) = part[field].as_str() {
                        state.references.insert(reference.to_owned());
                    }
                }
            }
        }
    }
    Json(json!({"stored": true}))
}
async fn chunk(
    State(server): State<Server>,
    Json(chunk): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let mut state = server.published.lock().unwrap();
    let reference = chunk["blobRef"].as_str().unwrap();
    // This is the real tool_output_upload contract: an authenticated guest may
    // upload a chunk only after a transcript has authorized its reference.
    if !state.references.contains(reference) {
        state.rejected_chunks += 1;
        return (
            StatusCode::CONFLICT,
            Json(json!({"error":"tool_output_reference_not_published"})),
        );
    }
    state.order.push("chunk".into());
    (StatusCode::OK, Json(json!({"stored":true})))
}
async fn setup(root: &Path) -> Arc<EngineCore> {
    let core = Arc::new(
        EngineCore::assemble_with_profile(
            EngineProfile::legacy_personal(root, "owner")
                .with_durable_command_commits()
                .with_managed_recovery()
                .with_preparation_pending(),
            Arc::new(HarnessRegistry::new()),
            HarnessId::Mock,
            None,
        )
        .unwrap(),
    );
    core.rpc_service().handle(methods::MUTATE, json!({
        "op":"createChat", "chatId":"session", "deviceId":core.device_id,
        "cwd":root, "config":{"harness":"mock","model":"fixture","sandbox":"workspace-write"}
    })).await.unwrap();
    core.workspace
        .rename_chat("session", "Publication fixture")
        .unwrap();
    core
}
fn boot() -> CloudRuntimeBootstrap {
    serde_json::from_value(json!({
        "workspaceId":"task","zuseAccountId":"owner","chatId":"session","initialSessionId":"session",
        "runtimeCredential":"synthetic","runtimeGeneration":1,"gatewayEpoch":1,
        "runtimeCredentialExpiresAt":9007199254740000i64,"gatewayUrl":"wss://fixture.invalid",
        "gatewayProtocol":"fixture","sealedTranscriptKey":"synthetic",
        "runtimeStorage":{"format":"zuse-rust-engine-v1","storageIncarnationId":"disk"},
        "commandAdmissionVersion":2,"rustToolOutputVersion":1
    })).unwrap()
}
fn append_tool(core: &EngineCore, handle: &Arc<zuse_engine::doc_host::ChatDocHandle>) -> String {
    let (reference, _) = core
        .doc_host
        .persist_tool_sidecar(
            "session",
            "assistant",
            &zuse_doc::SidecarPayload {
                part_id: "tool".into(),
                output: Some("completed shell output\n".into()),
                diff: None,
            },
        )
        .unwrap();
    let reference = reference.unwrap();
    let entry: zuse_doc::SessionMessageEntry = serde_json::from_value(json!({
        "id":"assistant","role":"assistant","deviceId":core.device_id,"createdAt":1,
        "parts":[{"kind":"tool","id":"tool","call":{"kind":"exec","command":"true"},
                  "resolved":true,"outputRef":reference}]
    }))
    .unwrap();
    handle.doc_arc().push_message(&entry).unwrap();
    reference
}

#[tokio::test]
async fn committed_head_recovers_failed_tool_capture_without_holding_a_sqlite_writer() {
    let dir = tempfile::tempdir().unwrap();
    let core = setup(dir.path()).await;
    let database = EngineProfile::legacy_personal(dir.path(), "owner")
        .store_root()
        .join("docs.sqlite3");
    let key = URL_SAFE_NO_PAD.encode([8_u8; 32]);
    let publisher = Publisher::open(&database, &key).unwrap();
    let boot = boot();
    let handle = core.doc_host.open_local("session").unwrap();
    let reference = append_tool(&core, &handle);
    assert!(!zuse_cloud_runtime::tool_output::guest::pending(&database).unwrap());
    let db = rusqlite::Connection::open(&database).unwrap();
    db.execute_batch("CREATE TRIGGER reject_tool_capture BEFORE INSERT ON zuse_cloud_tool_output_outbox BEGIN SELECT RAISE(ABORT,'fixture_capture_failure'); END;").unwrap();
    assert!(
        publisher
            .capture(&core, &boot, &[handle.clone()], false)
            .await
            .is_err()
    );
    let (version, pending_head): (i64, bool) = db.query_row(
        "SELECT version,uploads IS NOT NULL FROM zuse_cloud_projection_outbox WHERE session_id='session'",
        [], |r| Ok((r.get(0)?, r.get(1)?)),
    ).expect("the authorizing head must commit before fallible tool capture");
    assert_eq!(version, 1);
    assert!(pending_head);
    assert!(!zuse_cloud_runtime::tool_output::guest::pending(&database).unwrap());
    let published = Arc::new(Mutex::new(Published::default()));
    let server = Server {
        key: key.clone(),
        published: published.clone(),
    };
    let app = Router::new()
        .route(
            "/v1/cloud/workspaces/task/runtime/transcript-checkpoint",
            post(head),
        )
        .route("/v1/cloud/workspaces/task/runtime/tool-output", post(chunk))
        .with_state(server);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let authority = Authority::new(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let http = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    publisher.publish(&authority, &boot).await.unwrap();
    db.execute_batch("DROP TRIGGER reject_tool_capture;")
        .unwrap();
    // Reopening models a process loss after head persistence but before chunks.
    let reopened = Publisher::open(&database, &key).unwrap();
    reopened
        .capture(&core, &boot, &[handle], false)
        .await
        .expect("unchanged fingerprint must reconcile missing chunks after releasing its writer");
    let version_after: i64 = db
        .query_row(
            "SELECT version FROM zuse_cloud_projection_outbox WHERE session_id='session'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        version_after, version,
        "recovery must not create a duplicate head"
    );
    assert!(zuse_cloud_runtime::tool_output::guest::pending(&database).unwrap());
    reopened.publish(&authority, &boot).await.unwrap();
    let state = published.lock().unwrap();
    assert!(state.references.contains(&reference));
    assert_eq!(state.rejected_chunks, 0);
    assert_eq!(state.order, ["head:1", "chunk"]);
    drop(state);
    core.shutdown().await;
    http.abort();
}

#[derive(Default)]
struct PrefixMockState {
    heads: Vec<(Upload, usize)>,
    pages: Vec<(Upload, usize)>,
    preserved_mode: bool,
}

async fn prefix_head(
    State(state): State<Arc<Mutex<PrefixMockState>>>,
    Json(upload): Json<Upload>,
) -> Json<Value> {
    let wire_bytes = serde_json::to_vec(&upload).unwrap().len();
    let mut guard = state.lock().unwrap();
    let preserved = if guard.preserved_mode {
        upload.preserved_prefix_count.unwrap_or(0)
    } else {
        0
    };
    let cursor = upload.cursor.clone();
    guard.heads.push((upload, wire_bytes));
    if guard.preserved_mode {
        Json(
            json!({"applied": true, "cursor": cursor, "archiveRequested": false, "preservedPrefixCount": preserved}),
        )
    } else {
        Json(json!({"applied": true, "cursor": cursor, "archiveRequested": false}))
    }
}

async fn prefix_page(
    State(state): State<Arc<Mutex<PrefixMockState>>>,
    Json(upload): Json<Upload>,
) -> Json<Value> {
    let wire_bytes = serde_json::to_vec(&upload).unwrap().len();
    state.lock().unwrap().pages.push((upload, wire_bytes));
    Json(json!({"applied": true}))
}

fn push_text_message(
    core: &EngineCore,
    handle: &Arc<zuse_engine::doc_host::ChatDocHandle>,
    idx: usize,
    text: &str,
) {
    let entry: zuse_doc::SessionMessageEntry = serde_json::from_value(json!({
        "id": format!("msg-{idx}"),
        "role": if idx % 2 == 0 { "user" } else { "assistant" },
        "deviceId": core.device_id,
        "createdAt": idx as i64 + 1,
        "parts": [{"kind": "text", "id": format!("t-{idx}"), "text": text}]
    }))
    .unwrap();
    handle.doc_arc().push_message(&entry).unwrap();
}

async fn start_prefix_harness() -> (
    tempfile::TempDir,
    Arc<EngineCore>,
    Arc<zuse_engine::doc_host::ChatDocHandle>,
    Publisher,
    String,
    CloudRuntimeBootstrap,
    Authority,
    Arc<Mutex<PrefixMockState>>,
    tokio::task::JoinHandle<()>,
) {
    let dir = tempfile::tempdir().unwrap();
    let core = setup(dir.path()).await;
    let database = EngineProfile::legacy_personal(dir.path(), "owner")
        .store_root()
        .join("docs.sqlite3");
    let key = URL_SAFE_NO_PAD.encode([9_u8; 32]);
    let publisher = Publisher::open(&database, &key).unwrap();
    let mut boot = boot();
    boot.extra
        .insert("rustTaskHistoryPrefixDedup".into(), json!(true));
    let handle = core.doc_host.open_local("session").unwrap();
    let state = Arc::new(Mutex::new(PrefixMockState {
        preserved_mode: true,
        ..Default::default()
    }));
    let app = Router::new()
        .route(
            "/v1/cloud/workspaces/task/runtime/transcript-checkpoint",
            post(prefix_head),
        )
        .route(
            "/v1/cloud/workspaces/task/runtime/transcript-message-page",
            post(prefix_page),
        )
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let authority = Authority::new(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (
        dir, core, handle, publisher, key, boot, authority, state, server,
    )
}

#[tokio::test]
async fn prefix_dedup_skips_unchanged_older_pages_across_turns() {
    let (_dir, core, handle, publisher, key, boot, authority, state, server) =
        start_prefix_harness().await;
    let transcript_key = TranscriptKey::parse(&key).unwrap();
    for i in 0..220 {
        push_text_message(
            &core,
            &handle,
            i,
            &format!(
                "Turn {i:03} [tok:{:08x}]: inspected file crates/module_{}/handler_{}.rs line {} and verified projection diff.",
                (i as u64).wrapping_mul(2654435761) & 0xffff_ffff,
                i % 19,
                i % 11,
                (i * 17) % 900
            ),
        );
    }
    publisher
        .capture(&core, &boot, &[handle.clone()], false)
        .await
        .unwrap();
    publisher.publish(&authority, &boot).await.unwrap();
    {
        let guard = state.lock().unwrap();
        assert_eq!(guard.heads.len(), 1);
        assert_eq!(guard.pages.len(), 3, "turn 1 uploads all 3 older pages");
        assert!(guard.heads[0].0.preserved_prefix_count.is_none());
    }

    // Turns 2 and 3 append messages cleanly: server preserves unchanged older pages.
    let mut baseline_bytes = 0usize;
    let mut dedup_bytes = 0usize;
    let mut pages_skipped = 0usize;
    for turn in 0..2 {
        let head_before = state.lock().unwrap().heads.len();
        let pages_before = state.lock().unwrap().pages.len();
        let base_idx = 220 + turn * 5;
        for j in 0..5 {
            let id = base_idx + j;
            push_text_message(
                &core,
                &handle,
                id,
                &format!(
                    "Followup {id:03} [tok:{:08x}]: cloud workspace turn delta only.",
                    (id as u64).wrapping_mul(2654435761) & 0xffff_ffff
                ),
            );
        }
        publisher
            .capture(&core, &boot, &[handle.clone()], false)
            .await
            .unwrap();
        let head: Head = Head {
            slack_results: handle.doc_arc().slack_turn_results(),
            agent_usage: None,
            schema_version: 1,
            payload_format: zuse_cloud_projection::FORMAT.into(),
            workspace_id: boot.workspace_id.clone(),
            session_id: "session".into(),
            runtime_generation: boot.runtime_generation,
            cursor: Cursor {
                epoch: "baseline".into(),
                version: (turn + 2) as i64,
            },
            chat: core.workspace.chat("session").unwrap().unwrap(),
            conversations: vec![core.workspace.chat("session").unwrap().unwrap()],
            transcript: zuse_doc::TranscriptUpdate {
                frame: zuse_doc::TranscriptFrame::Reset {
                    reset: handle.doc_arc().read_entries().unwrap().into(),
                },
                context_usage: handle.doc_arc().context_usage(),
                thread_goal: handle.doc_arc().thread_goal(),
                rewind: None,
                replay_baseline: None,
                rejected_sends: Vec::new(),
            },
            queue: serde_json::to_value(handle.doc_arc().read_queue().unwrap()).unwrap(),
            queue_paused: false,
            older_message_sequence: None,
        };
        let all_uploads = zuse_cloud_projection::encode(head, &transcript_key).unwrap();
        pages_skipped += all_uploads.len() - 1;
        baseline_bytes += all_uploads
            .iter()
            .map(|u| serde_json::to_vec(u).unwrap().len())
            .sum::<usize>();

        publisher.publish(&authority, &boot).await.unwrap();
        let guard = state.lock().unwrap();
        assert_eq!(guard.heads.len(), head_before + 1);
        assert_eq!(
            guard.pages.len(),
            pages_before,
            "unchanged prefix pages must be skipped on turn {}",
            turn + 2
        );
        let (ref sent_head, head_bytes) = guard.heads[head_before];
        assert!(sent_head.preserved_prefix_count.is_some());
        dedup_bytes += head_bytes;
    }
    let saved = 100.0 * (1.0 - dedup_bytes as f64 / baseline_bytes as f64);
    println!(
        "MEASURED_PR7_DEDUP baseline_bytes={} dedup_bytes={} saved={:.1}% pages_skipped={}",
        baseline_bytes, dedup_bytes, saved, pages_skipped
    );
    assert!(saved > 50.0, "expected >50% deduction, got {saved:.1}%");

    core.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn prefix_dedup_falls_back_to_uploading_all_pages_when_server_returns_zero() {
    let (_dir, core, handle, publisher, _key, boot, authority, state, server) =
        start_prefix_harness().await;
    for i in 0..140 {
        push_text_message(&core, &handle, i, &format!("Initial message {i}"));
    }
    publisher
        .capture(&core, &boot, &[handle.clone()], false)
        .await
        .unwrap();
    publisher.publish(&authority, &boot).await.unwrap();

    // Simulate an older server (omits preservedPrefixCount) or PG miss (0).
    state.lock().unwrap().preserved_mode = false;
    let pages_before = state.lock().unwrap().pages.len();
    push_text_message(&core, &handle, 140, "Next message on older server");
    publisher
        .capture(&core, &boot, &[handle.clone()], false)
        .await
        .unwrap();
    publisher.publish(&authority, &boot).await.unwrap();
    let pages_after = state.lock().unwrap().pages.len();
    assert_eq!(
        pages_after - pages_before,
        2,
        "all older pages must upload cleanly when preservedPrefixCount is absent or 0"
    );

    core.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn oversized_older_entry_stops_prefix_before_itself_and_uploads_its_page() {
    let (_dir, core, handle, publisher, _key, boot, authority, state, server) =
        start_prefix_harness().await;
    let huge = "large_entry_chunk_".repeat(31 * 1024); // > 512 KiB uncompressed
    for i in 0..140 {
        if i == 20 {
            push_text_message(&core, &handle, i, &huge);
        } else {
            push_text_message(&core, &handle, i, &format!("Regular message {i}"));
        }
    }
    publisher
        .capture(&core, &boot, &[handle.clone()], false)
        .await
        .unwrap();
    publisher.publish(&authority, &boot).await.unwrap();

    let pages_before = state.lock().unwrap().pages.len();
    push_text_message(&core, &handle, 140, "Turn 2 message");
    publisher
        .capture(&core, &boot, &[handle.clone()], false)
        .await
        .unwrap();
    publisher.publish(&authority, &boot).await.unwrap();

    let guard = state.lock().unwrap();
    let last_head = &guard.heads.last().unwrap().0;
    assert_eq!(
        last_head.preserved_prefix_count,
        Some(20),
        "prefix must stop before oversized index 20 (1-based seq 21)"
    );
    let uploaded_pages = &guard.pages[pages_before..];
    assert_eq!(
        uploaded_pages.len(),
        1,
        "earlier clean page (before=13) skipped; page containing oversized entry (before=77) uploaded"
    );
    assert_eq!(uploaded_pages[0].0.before_sequence, Some(77));

    drop(guard);
    core.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn editing_an_older_entry_invalidates_prefix_from_edited_index_onward() {
    let (_dir, core, handle, publisher, _key, boot, authority, state, server) =
        start_prefix_harness().await;
    for i in 0..140 {
        if i == 39 {
            let entry: zuse_doc::SessionMessageEntry = serde_json::from_value(json!({
                "id": "msg-39",
                "role": "assistant",
                "deviceId": core.device_id,
                "createdAt": 40,
                "parts": [{
                    "kind": "tool",
                    "id": "tool-part-39",
                    "call": {"kind": "exec", "command": "echo before"},
                    "resolved": true
                }]
            }))
            .unwrap();
            handle.doc_arc().push_message(&entry).unwrap();
        } else {
            push_text_message(&core, &handle, i, &format!("Entry {i}"));
        }
    }
    publisher
        .capture(&core, &boot, &[handle.clone()], false)
        .await
        .unwrap();
    publisher.publish(&authority, &boot).await.unwrap();

    // Mutate older entry at 0-based index 39 (1-based sequence 40) and append msg 140.
    let updated_call: zuse_protocol::ToolCall =
        serde_json::from_value(json!({"kind": "exec", "command": "echo edited"})).unwrap();
    assert!(
        handle
            .doc_arc()
            .update_tool_call("tool-part-39", &updated_call)
            .unwrap()
    );
    push_text_message(&core, &handle, 140, "Turn 2 entry");

    let pages_before = state.lock().unwrap().pages.len();
    publisher
        .capture(&core, &boot, &[handle.clone()], false)
        .await
        .unwrap();
    publisher.publish(&authority, &boot).await.unwrap();

    let guard = state.lock().unwrap();
    let last_head = &guard.heads.last().unwrap().0;
    assert_eq!(
        last_head.preserved_prefix_count,
        Some(39),
        "prefix must stop before edited entry at index 39"
    );
    let uploaded_pages = &guard.pages[pages_before..];
    assert_eq!(uploaded_pages.len(), 1);
    assert_eq!(uploaded_pages[0].0.before_sequence, Some(77));

    drop(guard);
    core.shutdown().await;
    server.abort();
}

/// What a connected app shows and what the server has saved are written by
/// two roads from one conversation: the live watch joins a turn's segments,
/// the saved copy lists them. The app must not take the saved copy of what
/// it shows for an older one, or it would stop following the server.
#[tokio::test]
async fn the_saved_copy_of_a_live_transcript_is_not_older_than_it() {
    use zuse_doc::{MessagePart, MessageStatus, SegmentWriter, SessionMessageEntry};
    use zuse_model::cloud::precedes_shown;
    use zuse_protocol::AgentEvent;

    let dir = tempfile::tempdir().unwrap();
    let core = setup(dir.path()).await;
    let database = EngineProfile::legacy_personal(dir.path(), "owner")
        .store_root()
        .join("docs.sqlite3");
    let key = URL_SAFE_NO_PAD.encode([7_u8; 32]);
    let publisher = Publisher::open(&database, &key).unwrap();
    let boot = boot();
    let handle = core.doc_host.open_local("session").unwrap();
    let live = handle.watch_messages();
    // What the publisher would upload now, opened as the app opens it.
    let save = async || -> Vec<SessionMessageEntry> {
        publisher
            .capture(&core, &boot, &[handle.clone()], false)
            .await
            .unwrap();
        let db = rusqlite::Connection::open(&database).unwrap();
        let raw: String = db
            .query_row(
                "SELECT uploads FROM zuse_cloud_projection_outbox WHERE session_id='session'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        db.execute("UPDATE zuse_cloud_projection_outbox SET uploads=NULL", [])
            .unwrap();
        let uploads: Vec<Upload> = serde_json::from_str(&raw).unwrap();
        let upload = &uploads[0];
        let head: Head = TranscriptKey::parse(&key)
            .unwrap()
            .open("task", "session", &upload.cursor, None, &upload.ciphertext)
            .unwrap();
        let zuse_doc::TranscriptFrame::Reset { reset } = head.transcript.frame else {
            panic!("complete head required");
        };
        reset.to_vec()
    };
    let user = |id: &str| -> SessionMessageEntry {
        serde_json::from_value(json!({
            "id": id, "role": "user", "deviceId": core.device_id, "createdAt": 1,
            "parts": [{"kind": "text", "id": "t0", "text": "Look at the build"}]
        }))
        .unwrap()
    };
    let event = |value: Value| -> AgentEvent { serde_json::from_value(value).unwrap() };
    let doc = handle.doc_arc();
    doc.push_message(&user("ask")).unwrap();

    // One segment as the engine writes it, saved after every step.
    let steps = [
        json!({"type":"reasoningDelta","text":"The log first."}),
        json!({"type":"textDelta","text":"Looking"}),
        json!({"type":"textDelta","text":" at the log."}),
        json!({"type":"toolCall","id":"run","call":{"kind":"exec","command":"make"}}),
        json!({"type":"toolResult","id":"run","isError":false,"output":"line\n".repeat(20_000)}),
        json!({"type":"inputRequested","requestId":"which","questions":[
            {"id":"q","header":"Target","question":"Which one?","options":["a","b"]}]}),
        json!({"type":"inputResolved","requestId":"which","answers":[]}),
        json!({"type":"textDelta","text":"Building a."}),
    ];
    let mut folded: Vec<MessagePart> = Vec::new();
    let mut saved: Vec<Vec<SessionMessageEntry>> = Vec::new();
    let mut written = {
        let writer = SegmentWriter::begin(&doc, "turn", &core.device_id, 2).unwrap();
        writer.into_state()
    };
    for step in steps {
        zuse_doc::fold_event_into_parts(&mut folded, &event(step));
        let mut writer = SegmentWriter::resume(&doc, written.0, written.1);
        writer.sync(&folded).unwrap();
        written = writer.into_state();
        saved.push(save().await);
    }
    doc.set_message_status("turn", MessageStatus::Complete)
        .unwrap();
    saved.push(save().await);
    // The turn's later segments name their parts from the start again.
    for (id, text) in [("turn-2", "Half way."), ("turn-3", "Done.")] {
        let segment: SessionMessageEntry = serde_json::from_value(json!({
            "id": id, "role": "assistant", "deviceId": core.device_id, "createdAt": 3,
            "status": "complete", "continuationOf": "turn",
            "parts": [{"kind": "reasoning", "id": "r0", "text": "Next."},
                      {"kind": "text", "id": "t1", "text": text}]
        }))
        .unwrap();
        doc.push_message(&segment).unwrap();
        saved.push(save().await);
    }
    let shown = || live.borrow().entries.to_vec();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while shown().last().is_none_or(|row| row.parts.len() < 9) {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the live transcript has every segment");
    let screen = shown();
    assert_eq!(screen.len(), 2, "the segments are one message on screen");
    let (current, earlier) = saved.split_last().unwrap();
    assert_eq!(current.len(), 4, "and three in the saved copy");
    assert!(!precedes_shown(current, &screen), "the same moment");
    for (step, copy) in earlier.iter().enumerate() {
        assert!(precedes_shown(copy, &screen), "saved at step {step}");
        assert!(!precedes_shown(current, copy), "current after step {step}");
    }
    // A message later the saved copy is the newer one.
    doc.push_message(&user("ask-again")).unwrap();
    assert!(!precedes_shown(&save().await, &screen));
    core.shutdown().await;
}
