use super::*;
use gpui::{AppContext as _, TestAppContext};
use remote_connection::Status;
use serde_json::{Value, json};
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use tokio::{
    runtime::Runtime,
    sync::{mpsc, watch},
};
use zuse_rpc::{ClientFrame, ServerFrame};

pub(super) struct ScriptedRpc {
    requests: mpsc::Receiver<String>,
    replies: mpsc::Sender<String>,
}

impl ScriptedRpc {
    pub(super) fn new() -> (Self, RpcClient) {
        let (send, requests) = mpsc::channel(128);
        let (replies, receive) = mpsc::channel(128);
        (Self { requests, replies }, RpcClient::new(send, receive))
    }

    pub(super) fn requests(&mut self) -> Vec<ClientFrame> {
        let mut frames = Vec::new();
        while let Ok(frame) = self.requests.try_recv() {
            let frame: ClientFrame = serde_json::from_str(&frame).unwrap();
            if !frame.cancel {
                frames.push(frame);
            }
        }
        frames
    }

    pub(super) fn reply(&self, frame: ServerFrame) {
        self.replies
            .try_send(serde_json::to_string(&frame).unwrap())
            .unwrap();
    }

    fn item(&self, id: u64, item: Value) {
        self.reply(ServerFrame {
            id,
            item: Some(item),
            ..Default::default()
        });
    }

    fn end(&self, id: u64) {
        self.reply(ServerFrame {
            id,
            done: true,
            ..Default::default()
        });
    }
}

pub(super) fn runtime() -> Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

pub(super) fn pump(runtime: &Runtime, cx: &mut TestAppContext) {
    for _ in 0..4 {
        cx.run_until_parked();
        runtime.block_on(tokio::task::yield_now());
    }
    cx.run_until_parked();
}

struct Remote {
    client: RpcClient,
    status: watch::Receiver<Status>,
    revision: AtomicU64,
}

#[async_trait]
impl EngineBackend for Remote {
    fn client(&self) -> &RpcClient {
        &self.client
    }

    fn mode(&self) -> EngineMode {
        EngineMode::Remote {
            url: "memory://cloud".into(),
        }
    }

    fn cloud_workspace(&self) -> Option<String> {
        Some("workspace".into())
    }

    fn remote_status(&self) -> Option<watch::Receiver<Status>> {
        Some(self.status.clone())
    }

    fn connection_stopped(&self) -> bool {
        matches!(*self.status.borrow(), Status::Blocked(_))
    }

    fn connection_revision(&self) -> u64 {
        self.revision.load(Ordering::SeqCst)
    }

    async fn shutdown(&self) {}
}

fn remote() -> (
    ScriptedRpc,
    EngineHandle,
    Arc<Remote>,
    watch::Sender<Status>,
) {
    let (rpc, client) = ScriptedRpc::new();
    let (status, status_rx) = watch::channel(Status::Ready);
    let remote = Arc::new(Remote {
        client,
        status: status_rx,
        revision: AtomicU64::new(1),
    });
    let handle = EngineHandle {
        inner: remote.clone(),
        engine_info: EngineInfo {
            profile_id: None,
            device_id: "dev".into(),
            workspace_scope: WorkspaceScope::Local,
            cursor_sdk_version: None,
            capabilities: vec![zuse_protocol::capabilities::MESSAGE_QUEUE_V1.into()],
        },
        deferred_state: None,
        connection_revision: 1,
    };
    (rpc, handle, remote, status)
}

fn chat(title: &str) -> Chat {
    serde_json::from_value(json!({
        "id":"chat", "deviceId":"dev", "title":title, "archived":false,
        "createdAt":"2026-07-19T12:00:00Z",
        "sourceContext":{
            "checkoutId":"checkout", "repoRoot":"/work", "cwd":"/work", "branch":"topic",
            "observedAt":"2026-07-19T12:00:00Z"
        }
    }))
    .unwrap()
}

fn transcript(message: &str) -> Value {
    let entry = SessionMessageEntry {
        id: message.into(),
        role: zuse_doc::MessageRole::User,
        parts: Vec::new(),
        created_at: 0,
        device_id: "dev".into(),
        status: None,
        continuation_of: None,
        duration_ms: None,
    };
    json!(zuse_doc::TranscriptUpdate {
        frame: TranscriptFrame::reset(&[entry]),
        context_usage: None,
        replay_baseline: None,
    })
}

// Both transcript watches share an RPC method, with different document ids.
fn watch_key(request: &ClientFrame) -> Option<&str> {
    match request.method.as_deref()? {
        methods::WATCH_DOC_MESSAGES => request.params["chatId"].as_str(),
        method @ (methods::WATCH_CHATS
        | methods::WATCH_SESSIONS
        | methods::WATCH_QUEUE
        | methods::WATCH_CHECKOUT_CHANGE_REQUEST) => Some(method),
        _ => None,
    }
}

fn live_watches(rpc: &mut ScriptedRpc) -> HashMap<String, u64> {
    let mut seen = HashMap::new();
    for request in rpc.requests() {
        if let Some(key) = watch_key(&request) {
            assert!(
                seen.insert(key.to_owned(), request.id).is_none(),
                "duplicate watch for {key}"
            );
        }
    }
    assert_eq!(seen.len(), 6, "watch requests: {seen:?}");
    seen
}

fn deliver(rpc: &ScriptedRpc, ids: &HashMap<String, u64>, value: &str) {
    rpc.item(ids[methods::WATCH_CHATS], json!([chat(value)]));
    rpc.item(ids[methods::WATCH_SESSIONS], json!([{
        "chatId":"chat", "deviceId":"dev", "status":"working", "updatedAt":Utc::now(), "notice":value
    }]));
    rpc.item(
        ids[methods::WATCH_QUEUE],
        json!({"items":[zuse_doc::QueuedMessage::new(value, value, "dev")]}),
    );
    rpc.item(ids[methods::WATCH_CHECKOUT_CHANGE_REQUEST], json!({
        "checkoutId":"checkout", "deviceId":"dev", "cwd":"/work", "branch":"topic", "updatedAt":Utc::now(), "error":value
    }));
    rpc.item(ids["chat"], transcript(value));
    rpc.item(ids["subagent"], transcript(value));
}

fn assert_frames(state: &Entity<AppState>, cx: &mut TestAppContext, value: &str) {
    state.read_with(cx, |state, _| {
        assert_eq!(state.chats[0].title.as_deref(), Some(value));
        assert_eq!(state.sessions[0].notice.as_deref(), Some(value));
        assert_eq!(state.queue[0].id, value);
        assert_eq!(
            state.change_request_error_for_chat(&state.chats[0]),
            Some(value)
        );
        assert_eq!(state.transcript[0].id, value);
        assert_eq!(state.sub_transcript("subagent")[0].id, value);
    });
}

#[gpui::test]
fn cloud_watches_wait_for_reconnect_and_reopen_after_sleep(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _entered = runtime.enter();
    let (mut rpc, handle, backend, status) = remote();
    let state = cx.new(|_| AppState::new());
    state.update(cx, |state, cx| {
        state.chats.push(chat("saved"));
        state.selected_chat = Some("chat".into());
        state.attach_engine(handle, cx);
        state.watch_subagent_doc("subagent".into(), cx);
    });
    pump(&runtime, cx);
    let first = live_watches(&mut rpc);
    deliver(&rpc, &first, "initial");
    pump(&runtime, cx);
    assert_frames(&state, cx, "initial");

    status.send_replace(Status::Reconnecting);
    for id in first.into_values() {
        rpc.end(id);
    }
    pump(&runtime, cx);
    cx.background_executor
        .advance_clock(Duration::from_secs(30));
    pump(&runtime, cx);
    assert!(
        rpc.requests()
            .iter()
            .all(|request| watch_key(request).is_none())
    );

    backend.revision.store(2, Ordering::SeqCst);
    status.send_replace(Status::Ready);
    pump(&runtime, cx);
    let recovered = live_watches(&mut rpc);
    deliver(&rpc, &recovered, "reconnected");
    pump(&runtime, cx);
    assert_frames(&state, cx, "reconnected");

    status.send_replace(Status::Blocked(
        zuse_engine::cloud::environment::PAUSED_MESSAGE.into(),
    ));
    for id in recovered.into_values() {
        rpc.end(id);
    }
    pump(&runtime, cx);
    assert!(state.read_with(cx, |state, _| state.computer_asleep()));
    cx.background_executor
        .advance_clock(Duration::from_secs(30));
    pump(&runtime, cx);
    assert!(
        rpc.requests()
            .iter()
            .all(|request| watch_key(request).is_none())
    );

    let (mut woken, handle, _, _status) = remote();
    state.update(cx, |state, cx| state.attach_engine(handle, cx));
    pump(&runtime, cx);
    let attached = live_watches(&mut woken);
    deliver(&woken, &attached, "woken");
    pump(&runtime, cx);
    assert_frames(&state, cx, "woken");
}

#[gpui::test]
fn queue_watch_backs_off_across_rejections_and_empty_streams(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _entered = runtime.enter();
    let (mut rpc, client) = ScriptedRpc::new();
    let state = cx.new(|cx| {
        let mut state = AppState::new();
        state.selected_chat = Some("chat".into());
        let handle = EngineHandle::from_test_client(client);
        state.engine = Some(handle.clone());
        state.queue_task = Some(spawn_queue_watch(cx, handle, "chat".into()));
        state
    });
    let queue_ids = |rpc: &mut ScriptedRpc| {
        rpc.requests()
            .into_iter()
            .filter(|request| request.method.as_deref() == Some(methods::WATCH_QUEUE))
            .map(|request| request.id)
            .collect::<Vec<_>>()
    };
    pump(&runtime, cx);
    let mut id = queue_ids(&mut rpc)[0];
    for (attempt, delay) in [2, 4, 8, 15, 15].into_iter().enumerate() {
        if attempt == 0 {
            rpc.reply(ServerFrame {
                id,
                err: Some("Unavailable".into()),
                ..Default::default()
            });
        } else {
            rpc.reply(ServerFrame {
                id,
                ok: Some(Value::Null),
                ..Default::default()
            });
            rpc.end(id);
        }
        pump(&runtime, cx);
        cx.background_executor
            .advance_clock(Duration::from_secs(delay - 1));
        pump(&runtime, cx);
        assert!(
            queue_ids(&mut rpc).is_empty(),
            "early retry on attempt {attempt}"
        );
        cx.background_executor.advance_clock(Duration::from_secs(1));
        pump(&runtime, cx);
        let next = queue_ids(&mut rpc);
        assert_eq!(next.len(), 1, "retry on attempt {attempt}");
        id = next[0];
    }
    rpc.item(
        id,
        json!({"items":[zuse_doc::QueuedMessage::new("healthy", "healthy", "dev")]}),
    );
    rpc.end(id);
    pump(&runtime, cx);
    assert_eq!(
        state.read_with(cx, |state, _| state.queue[0].id.clone()),
        "healthy"
    );
    cx.background_executor.advance_clock(Duration::from_secs(2));
    pump(&runtime, cx);
    assert_eq!(
        queue_ids(&mut rpc).len(),
        1,
        "a valid frame resets the delay"
    );
}

#[gpui::test]
fn wake_uses_the_replacement_controller_and_keeps_sleep_state_on_failure(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _entered = runtime.enter();
    let (mut retired, old_client) = ScriptedRpc::new();
    let (mut controller, client) = ScriptedRpc::new();
    let local = cx.new(|_| {
        let mut state = AppState::new();
        state.engine = Some(EngineHandle::from_test_client(client));
        state
    });
    cx.update(|cx| {
        gpui_tokio::init_from_handle(cx, runtime.handle().clone());
        crate::computers::claim_this_computer(&local, cx);
    });
    let data = tempfile::tempdir().unwrap();
    let state = cx.new(|_| {
        let mut state = AppState::new();
        state.connection =
            ConnectionStatus::Failed(zuse_engine::cloud::environment::PAUSED_MESSAGE.into());
        state.boot_attempt.cloud = Some(EngineBootConfig {
            target: Some(RemoteTarget::Cloud(CloudTarget {
                controller: EngineHandle::from_test_client(old_client),
                subject: "owner".into(),
                organization: None,
                workspace: "workspace".into(),
                initial_session: "chat".into(),
            })),
            data_dir: data.path().into(),
            ipc_port: 0,
            edge_url: "http://127.0.0.1:1".into(),
            edge_token: None,
            org_id: None,
            workos_client_id: None,
            default_harness: HarnessId::Mock,
        });
        state
    });
    let wake = |cx: &mut TestAppContext, controller: &mut ScriptedRpc| {
        cx.update(|cx| AppState::wake_computer(state.clone(), cx));
        pump(&runtime, cx);
        let request = controller
            .requests()
            .into_iter()
            .find(|request| request.method.as_deref() == Some(methods::CLOUD_ENVIRONMENT))
            .expect("Wake must use the active controller");
        assert_eq!(request.params["interactiveResume"], true);
        request.id
    };
    let failed = wake(cx, &mut controller);
    controller.item(
        failed,
        json!({"state":"failed", "message":"Wake interrupted"}),
    );
    pump(&runtime, cx);
    state.read_with(cx, |state, _| {
        assert!(state.computer_asleep());
        assert!(!state.connecting_now());
        assert!(state.computer_wake_error().is_some());
    });

    let ready = wake(cx, &mut controller);
    controller.item(ready, json!({"state":"ready"}));
    pump(&runtime, cx);
    let auth = controller
        .requests()
        .into_iter()
        .find(|request| request.method.as_deref() == Some(methods::CLOUD_ACCOUNT_STATUS))
        .expect("attachment must also use the active controller");
    assert!(retired.requests().is_empty());
    controller.end(auth.id);
    pump(&runtime, cx);
    state.read_with(cx, |state, _| {
        assert!(state.computer_asleep());
        assert!(!state.connecting_now());
    });
}
