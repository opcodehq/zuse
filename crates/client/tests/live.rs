//! Live mode against an in-process edge (tests/support/mock_edge.rs): the
//! registry through zuse-sync's mock server (the production merge fn) and a
//! chat2 room speaking the real frame protocol. The test plays the host
//! engine: it seeds registry rows through its own `RegistryClient` and
//! answers commands by injecting Loro updates into the room.

mod support;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Utc;
use loro::{ExportMode, LoroDoc};
use support::mock_edge::MockEdge;
use zuse_client::events::NullListener;
use zuse_client::{Client, ClientConfig, Credentials, MessageRole, SendOutcome, SendRequest};
use zuse_doc::{
    MessagePart, RegistryDoc, SessionCommandPayload, SessionCommandStatus, SessionDoc,
    SessionMessageEntry,
};
use zuse_protocol::{Chat, ChatConfig, Device, HarnessId, SandboxLevel, Space};
use zuse_sync::RegistryClient;

const HOST: &str = "dev-mac";
const CHAT: &str = "chat-live";
const SPACE: &str = "space-live";

fn wait_for(what: &str, timeout: Duration, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(start.elapsed() < timeout, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn host_rows(now: chrono::DateTime<Utc>) -> (Device, Space, Chat) {
    let device = Device {
        id: HOST.into(),
        name: "MacBook Pro".into(),
        platform: "macos".into(),
        last_seen_at: Some(now),
        created_at: Some(now),
        version: Some(env!("CARGO_PKG_VERSION").into()),
        cursor_sdk_version: None,
        capabilities: zuse_client::rpc::capability::ALL_QUEUE
            .iter()
            .map(|c| (*c).to_owned())
            .collect(),
    };
    let space = Space {
        id: SPACE.into(),
        device_id: HOST.into(),
        path: "/Users/dev/live".into(),
        name: Some("Live".into()),
        git_detected: true,
        git_checked_at: None,
        checkout_id: None,
        repository_id: None,
        remote_repository: None,
        created_at: now,
    };
    let chat = Chat {
        id: CHAT.into(),
        device_id: HOST.into(),
        title: Some("Live chat".into()),
        archived: false,
        cwd: Some("/Users/dev/live".into()),
        branch: Some("main".into()),
        checkout_id: None,
        source_context: Some(zuse_protocol::ConversationSourceContext {
            checkout_id: "co-live".into(),
            repo_root: "/Users/dev/live".into(),
            cwd: "/Users/dev/live".into(),
            branch: "feature/live".into(),
            head_sha: None,
            observed_at: now,
        }),
        config: Some(ChatConfig {
            plan: false,
            harness: HarnessId::ClaudeCode,
            model: Some("claude-opus-5".into()),
            reasoning: None,
            model_options: Default::default(),
            sandbox: SandboxLevel::WorkspaceWrite,
        }),
        last_message_preview: None,
        last_message_at: Some(now),
        created_at: now,
        harness_session_id: None,
        harness_session_cwd: None,
        space_id: Some(SPACE.into()),
        last_seen_at: Some(now),
        room_gen: Some(2),
        parent_chat_id: None,
        thread_id: None,
    };
    (device, space, chat)
}

/// The "host engine" side of the registry.
struct HostRegistry {
    doc: Arc<Mutex<RegistryDoc>>,
    client: RegistryClient,
}

impl HostRegistry {
    async fn start(edge: &MockEdge) -> Self {
        let doc = Arc::new(Mutex::new(RegistryDoc::new(HOST)));
        {
            let (device, space, chat) = host_rows(Utc::now());
            let mut doc = doc.lock().unwrap();
            doc.upsert_device(&device).unwrap();
            doc.upsert_space(&space).unwrap();
            doc.upsert_chat(&chat).unwrap();
        }
        let client = RegistryClient::connect(&edge.registry.url(), doc.clone(), HOST)
            .await
            .unwrap();
        client.nudge();
        client.set_presence(zuse_client_now());
        Self { doc, client }
    }
}

fn zuse_client_now() -> i64 {
    Utc::now().timestamp_millis()
}

fn phone(edge: &MockEdge, dir: &std::path::Path) -> Client {
    let mut config = ClientConfig::new(edge.edge_url(), dir);
    config.device_id = "ios-live".into();
    config.device_name = "Live iPhone".into();
    Client::new(
        config,
        Credentials::Dev {
            user_id: "user-1".into(),
            org_id: "org-1".into(),
        },
        Arc::new(NullListener),
    )
    .unwrap()
}

/// Host side of one turn: adopt the phone's run command, write the user
/// entry under the client-minted id and a finished assistant reply.
fn host_answers(edge: &MockEdge, host_doc: &LoroDoc) -> Option<String> {
    for row in edge.rows(CHAT) {
        let _ = host_doc.import(&row.bytes);
    }
    let session = SessionDoc::from_doc(host_doc.clone());
    let commands = session.read_commands().ok()?;
    let (command_id, message_id, prompt) = commands.iter().find_map(|c| match &c.payload {
        SessionCommandPayload::Run {
            request,
            message_id,
        } if c.status == SessionCommandStatus::Pending => {
            Some((c.id.clone(), message_id.clone(), request.prompt.clone()))
        }
        _ => None,
    })?;
    let before = host_doc.oplog_vv();
    session
        .set_command_status(&command_id, SessionCommandStatus::Applied, None)
        .unwrap();
    let now = zuse_client_now();
    let entry = |id: &str, role, device: &str, text: &str| SessionMessageEntry {
        id: id.into(),
        role,
        parts: vec![MessagePart::Text {
            id: "t0".into(),
            text: text.into(),
        }],
        created_at: now,
        device_id: device.into(),
        status: Some(zuse_doc::MessageStatus::Complete),
        continuation_of: None,
        duration_ms: None,
    };
    session
        .push_message(&entry(&message_id, MessageRole::User, "ios-live", &prompt))
        .unwrap();
    session
        .push_message(&entry(
            "reply-1",
            MessageRole::Assistant,
            HOST,
            "Hello from the host.",
        ))
        .unwrap();
    host_doc.commit();
    let update = host_doc.export(ExportMode::updates(&before)).unwrap();
    edge.inject(CHAT, HOST, update);
    Some(message_id)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sends_survive_a_room_outage_and_deliver_on_rejoin() {
    let edge = MockEdge::start().await;
    let _host = HostRegistry::start(&edge).await;
    edge.refuse_chat_joins(true);
    let dir = tempfile::tempdir().unwrap();
    let client = phone(&edge, dir.path());
    tokio::task::spawn_blocking({
        let client = client.clone();
        move || {
            wait_for("chat row", Duration::from_secs(10), || {
                client.workspace().session(CHAT).is_some()
            })
        }
    })
    .await
    .unwrap();
    let session = client.open_session(CHAT).unwrap();
    session
        .send(SendRequest::text("while the room is down"))
        .unwrap();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(edge.rows(CHAT).is_empty(), "room refused");
    assert_eq!(session.snapshot().pending.len(), 1, "durable echo stays");
    let store = zuse_sync::DocsStore::open(dir.path()).unwrap();
    assert!(
        store
            .sync_job_version(CHAT, "viewer-delivery")
            .unwrap()
            .is_some(),
        "an early successful wake cannot retire unpushed rows"
    );
    assert_eq!(edge.last_nudge_row_count(CHAT), Some(0));

    // The room comes back: the join loop retries (never one-shot) and the
    // outbox delivers.
    edge.refuse_chat_joins(false);
    let start = Instant::now();
    while edge.rows(CHAT).is_empty() {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "outbox never delivered"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let start = Instant::now();
    while store
        .sync_job_version(CHAT, "viewer-delivery")
        .unwrap()
        .is_some()
    {
        assert!(start.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        edge.last_nudge_row_count(CHAT).unwrap() > 0,
        "the final host wake follows command publication"
    );
    let host_doc = LoroDoc::new();
    let start = Instant::now();
    while host_answers(&edge, &host_doc).is_none() {
        assert!(start.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::task::spawn_blocking({
        let session = session.clone();
        move || {
            wait_for("adopted after rejoin", Duration::from_secs(10), || {
                session.snapshot().pending.is_empty()
            })
        }
    })
    .await
    .unwrap();
    client.shutdown();
}

// ── device relay ─────────────────────────────────────────────────────────

async fn await_chat(client: &Client, chat: &str) {
    let start = Instant::now();
    while client.workspace().session(chat).is_none() {
        assert!(start.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn immediate_exit_after_first_send_recovers_new_chat_on_each_host_platform() {
    for (platform, harness) in [
        ("windows", HarnessId::Codex),
        ("macos", HarnessId::Cursor),
        ("linux", HarnessId::ClaudeCode),
    ] {
        let edge = MockEdge::start().await;
        let host = HostRegistry::start(&edge).await;
        let (mut device, _, _) = host_rows(Utc::now());
        device.platform = platform.into();
        host.doc.lock().unwrap().upsert_device(&device).unwrap();
        host.client.nudge();
        edge.refuse_chat_joins(true);
        edge.nudge_status(500);
        let dir = tempfile::tempdir().unwrap();
        let client = phone(&edge, dir.path());
        await_chat(&client, CHAT).await;
        let chat = client
            .create_session(zuse_client::NewSession {
                target: zuse_client::SessionTarget::Project {
                    space_id: SPACE.into(),
                },
                config: Some(ChatConfig {
                    plan: false,
                    harness,
                    model: None,
                    reasoning: None,
                    model_options: Default::default(),
                    sandbox: SandboxLevel::WorkspaceWrite,
                }),
                branch: None,
                cwd: None,
                title: None,
            })
            .unwrap();
        let session = client.open_session(&chat).unwrap();
        let SendOutcome::Started { message_id } = session
            .send(SendRequest::text("first message before closing"))
            .unwrap()
        else {
            panic!()
        };
        // No background flush, debounce sleep, or incoming host acknowledgement.
        let store = zuse_sync::DocsStore::open(dir.path()).unwrap();
        let bytes = store
            .load_snapshot(zuse_doc::REGISTRY_DOC_ID)
            .unwrap()
            .unwrap();
        let saved = RegistryDoc::from_bytes(&bytes, "ios-live").unwrap();
        assert!(
            saved.chat(&chat).unwrap().is_some(),
            "{platform}: first send returned before its registry row was saved"
        );
        assert!(!session.snapshot().working);
        client.shutdown();
        drop(session);
        drop(client);
        edge.refuse_chat_joins(false);
        edge.nudge_status(200);
        let restarted = phone(&edge, dir.path());
        assert!(
            restarted.workspace().session(&chat).is_some(),
            "{platform}: new registry row was not durable"
        );
        let store = zuse_sync::DocsStore::open(dir.path()).unwrap();
        let start = Instant::now();
        while edge.rows(&chat).is_empty()
            || edge.nudges(&chat) == 0
            || store.has_pending_chat_updates(&chat).unwrap()
            || store
                .sync_job_version(&chat, "viewer-delivery")
                .unwrap()
                .is_some()
        {
            assert!(
                start.elapsed() < Duration::from_secs(15),
                "{platform}: first send was stranded without a UI open"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let doc = SessionDoc::from_doc(LoroDoc::new());
        for row in edge.rows(&chat) {
            doc.doc().import(&row.bytes).unwrap();
        }
        let commands = doc.read_commands().unwrap();
        assert_eq!(
            commands.len(),
            1,
            "{platform}: recovery duplicated the command"
        );
        assert!(
            matches!(&commands[0].payload, SessionCommandPayload::Run { request, message_id: id } if id.as_str() == message_id.as_str() && request.harness == Some(harness))
        );
        restarted.shutdown();
    }
}
