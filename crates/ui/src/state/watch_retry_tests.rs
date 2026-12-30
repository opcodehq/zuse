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

pub(crate) struct ScriptedRpc {
    requests: mpsc::Receiver<String>,
    replies: mpsc::Sender<String>,
}

impl ScriptedRpc {
    pub(crate) fn new() -> (Self, RpcClient) {
        let (send, requests) = mpsc::channel(128);
        let (replies, receive) = mpsc::channel(128);
        (Self { requests, replies }, RpcClient::new(send, receive))
    }

    fn frames(&mut self) -> Vec<ClientFrame> {
        let mut frames = Vec::new();
        while let Ok(frame) = self.requests.try_recv() {
            frames.push(serde_json::from_str(&frame).unwrap());
        }
        frames
    }

    pub(crate) fn requests(&mut self) -> Vec<ClientFrame> {
        self.frames()
            .into_iter()
            .filter(|frame| !frame.cancel)
            .collect()
    }

    pub(crate) fn reply(&self, frame: ServerFrame) {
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

pub(crate) fn runtime() -> Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

pub(crate) fn pump(runtime: &Runtime, cx: &mut TestAppContext) {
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
            device_name: None,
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
        thread_goal: None,
        rewind: None,
        replay_baseline: None,
        rejected_sends: Vec::new(),
    })
}

fn guest_method(request: &ClientFrame) -> Option<(&str, &Value)> {
    match request.method.as_deref()? {
        methods::CLOUD_RPC => Some((
            request.params["method"].as_str()?,
            &request.params["params"],
        )),
        method => Some((method, &request.params)),
    }
}

// Both transcript watches share an RPC method, with different document ids.
fn watch_key(request: &ClientFrame) -> Option<&str> {
    let (method, params) = guest_method(request)?;
    match method {
        methods::WATCH_DOC_MESSAGES => params["chatId"].as_str(),
        methods::WATCH_CHATS
        | methods::WATCH_SESSIONS
        | methods::WATCH_QUEUE
        | methods::WATCH_CHECKOUT_CHANGE_REQUEST
        | zuse_protocol::project_creation::WATCH => Some(method),
        _ => None,
    }
}

/// `queue`: a cloud computer's chats read no queue from its engine (their
/// queue is the server's message records), so that watch is never opened.
fn live_watches(rpc: &mut ScriptedRpc, queue: bool) -> HashMap<String, ClientFrame> {
    let mut seen = HashMap::new();
    for request in rpc.requests() {
        if let Some(key) = watch_key(&request).map(str::to_owned) {
            assert!(!seen.contains_key(&key), "duplicate watch for {key}");
            seen.insert(key, request);
        }
    }
    assert_eq!(seen.contains_key(methods::WATCH_QUEUE), queue);
    assert_eq!(
        seen.len(),
        6 + usize::from(queue),
        "watch requests: {seen:?}"
    );
    seen
}

fn project_creation(id: &str) -> Value {
    json!({
        "id":id, "deviceId":"dev", "destination":"/work", "stage":"cloning", "status":"running",
        "request":{"id":id,"name":"work","parent":"/","source":{"kind":"clone","url":"https://example.test/work"}}
    })
}

fn deliver(rpc: &ScriptedRpc, watches: &HashMap<String, ClientFrame>, value: &str) {
    for (key, item) in [
        (methods::WATCH_CHATS, json!([chat(value)])),
        (
            methods::WATCH_SESSIONS,
            json!([{
                "chatId":"chat", "deviceId":"dev", "status":"working", "updatedAt":Utc::now(), "notice":value
            }]),
        ),
        (
            methods::WATCH_QUEUE,
            json!({"items":[zuse_doc::QueuedMessage::new(value, value, "dev")]}),
        ),
        (
            methods::WATCH_CHECKOUT_CHANGE_REQUEST,
            json!({
                "checkoutId":"checkout", "deviceId":"dev", "cwd":"/work", "branch":"topic", "updatedAt":Utc::now(), "error":value
            }),
        ),
        (
            zuse_protocol::project_creation::WATCH,
            json!([project_creation(value)]),
        ),
        ("chat", transcript(value)),
        ("subagent", transcript(value)),
    ] {
        if key == methods::WATCH_QUEUE && !watches.contains_key(key) {
            continue;
        }
        let request = &watches[key];
        let frame = if request.method.as_deref() == Some(methods::CLOUD_RPC) {
            json!({"id":request.params["requestId"],"item":item})
        } else {
            item
        };
        rpc.item(request.id, frame);
    }
}

fn assert_frames(state: &Entity<AppState>, cx: &mut TestAppContext, value: &str, queue: bool) {
    state.read_with(cx, |state, _| {
        assert_eq!(state.chats[0].title.as_deref(), Some(value));
        assert_eq!(state.sessions[0].notice.as_deref(), Some(value));
        let queued: Vec<&str> = state.queue.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(queued, if queue { vec![value] } else { Vec::new() });
        assert_eq!(
            state.change_request_error_for_chat(&state.chats[0]),
            Some(value)
        );
        assert_eq!(state.transcript[0].id, value);
        assert_eq!(state.sub_transcript("subagent")[0].id, value);
        assert_eq!(state.project_creations["dev"][0].id, value);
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
    let first = live_watches(&mut rpc, true);
    deliver(&rpc, &first, "initial");
    pump(&runtime, cx);
    assert_frames(&state, cx, "initial", true);

    status.send_replace(Status::Reconnecting);
    for request in first.into_values() {
        rpc.end(request.id);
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
    let recovered = live_watches(&mut rpc, true);
    deliver(&rpc, &recovered, "reconnected");
    pump(&runtime, cx);
    assert_frames(&state, cx, "reconnected", true);

    status.send_replace(Status::Blocked(
        zuse_engine::cloud::environment::PAUSED_MESSAGE.into(),
    ));
    for request in recovered.into_values() {
        rpc.end(request.id);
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

    // The native conversation may detach before the user opens another tab.
    state.update(cx, |state, cx| {
        state.unwatch_subagent_doc("subagent");
        state.detach_cloud_conversation_execution(cx);
        state.watch_subagent_doc("subagent".into(), cx);
    });
    let (mut woken, handle, _, _status) = remote();
    state.update(cx, |state, cx| {
        state.attach_cloud_conversation(handle, "chat".into(), cx)
    });
    pump(&runtime, cx);
    let attached = live_watches(&mut woken, true);
    deliver(&woken, &attached, "woken");
    pump(&runtime, cx);
    assert_frames(&state, cx, "woken", true);
}

/// Staging, 2026-12-24: an Intern's computer woke, and a thread it started
/// had no "Open" and no Background work row until another Intern was opened.
/// Its list still asked the connection that had ended.
#[gpui::test]
fn an_interns_list_follows_the_connection(cx: &mut TestAppContext) {
    fn asked(rpc: &mut ScriptedRpc) -> Vec<ClientFrame> {
        let mut requests = rpc.requests();
        requests.retain(|request| {
            guest_method(request)
                .is_some_and(|(method, _)| method == zuse_protocol::control::WATCH_INTERNS)
        });
        requests
    }
    fn list(rpc: &ScriptedRpc, request: &ClientFrame, threads: &[&str]) {
        let workers: Vec<Value> = threads
            .iter()
            .map(|id| {
                json!({"chatId":id, "deviceId":"dev", "spaceId":"", "objective":"Work",
                    "followups":0})
            })
            .collect();
        let item = json!([{
            "id":"seo", "revision":1 + threads.len(),
            "config":{"name":"seo agent", "purpose":"", "homeDeviceId":"dev", "workerDeviceId":"dev",
                "repositories":[], "coordinatorModel":{"harness":"codex", "model":null},
                "maxConcurrentWorkers":4, "maxFollowups":3},
            "status":"active", "coordinatorChatId":"intern-seo-0",
            "previousCoordinatorChats":[], "workers":workers, "decisions":[], "issues":[]
        }]);
        let frame = if request.method.as_deref() == Some(methods::CLOUD_RPC) {
            json!({"id":request.params["requestId"],"item":item})
        } else {
            item
        };
        rpc.item(request.id, frame);
    }
    let runtime = runtime();
    let _entered = runtime.enter();
    let interns = |mut engine: EngineHandle| {
        let capability = zuse_protocol::interns::CAPABILITY.to_owned();
        engine.engine_info.capabilities.push(capability);
        engine
    };
    let state = cx.new(|_| AppState::new());
    let threads = |cx: &mut TestAppContext| {
        state.read_with(cx, |state, _| {
            let workers = state.interns.iter().flat_map(|intern| &intern.workers);
            workers.map(|w| w.chat_id.clone()).collect::<Vec<_>>()
        })
    };

    let (mut rpc, handle, backend, status) = remote();
    state.update(cx, |state, cx| state.attach_engine(interns(handle), cx));
    pump(&runtime, cx);
    let first = asked(&mut rpc);
    assert_eq!(first.len(), 1);
    list(&rpc, &first[0], &[]);
    pump(&runtime, cx);

    // The same computer over a new connection.
    status.send_replace(Status::Reconnecting);
    backend.revision.store(2, Ordering::SeqCst);
    status.send_replace(Status::Ready);
    pump(&runtime, cx);
    let second = asked(&mut rpc);
    assert_eq!(second.len(), 1, "asked once, on the new connection");
    list(&rpc, &second[0], &["one"]);
    pump(&runtime, cx);
    assert_eq!(threads(cx), ["one"]);

    // It slept and woke: another attachment, with nothing detached before.
    let (mut woken, handle, _, _status) = remote();
    state.update(cx, |state, cx| state.attach_engine(interns(handle), cx));
    pump(&runtime, cx);
    let third = asked(&mut woken);
    assert_eq!(third.len(), 1, "asked once, of the computer that woke");
    list(&woken, &third[0], &["one", "two"]);
    pump(&runtime, cx);
    assert_eq!(threads(cx), ["one", "two"]);
    cx.background_executor
        .advance_clock(Duration::from_secs(30));
    pump(&runtime, cx);
    assert!(
        asked(&mut rpc).is_empty(),
        "nobody asks the ended connection"
    );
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

struct WakeFixture {
    state: Entity<AppState>,
    controller: ScriptedRpc,
    retired: ScriptedRpc,
    _local: Entity<AppState>,
    _data: tempfile::TempDir,
}

impl WakeFixture {
    fn new(runtime: &Runtime, cx: &mut TestAppContext) -> Self {
        let (retired, old_client) = ScriptedRpc::new();
        let (controller, client) = ScriptedRpc::new();
        let local = cx.new(|_| {
            let mut state = AppState::new();
            state.set_test_engine(EngineHandle::from_test_client(old_client));
            state
        });
        // The computer was opened before this one's engine was replaced.
        let opened = local.read_with(cx, |state, _| state.controller().unwrap());
        local.update(cx, |state, _| {
            state.set_test_engine(EngineHandle::from_test_client(client))
        });
        cx.update(|cx| {
            gpui_tokio::init_from_handle(cx, runtime.handle().clone());
            crate::computers::claim_this_computer(&local, cx);
        });
        let data = tempfile::tempdir().unwrap();
        let state = cx.new(|_| {
            let mut state = AppState::new();
            state.chats.push(chat("saved"));
            state.selected_chat = Some("chat".into());
            state.connection =
                ConnectionStatus::Failed(zuse_engine::cloud::environment::PAUSED_MESSAGE.into());
            state.boot_attempt.cloud = Some(EngineBootConfig {
                target: Some(RemoteTarget::Cloud(CloudTarget {
                    controller: opened,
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
        Self {
            state,
            controller,
            retired,
            _local: local,
            _data: data,
        }
    }

    fn request(&mut self, method: &str) -> ClientFrame {
        let requests = self.controller.requests();
        requests
            .into_iter()
            .find(|request| guest_method(request).is_some_and(|(name, _)| name == method))
            .unwrap_or_else(|| panic!("missing {method} on the active controller"))
    }

    fn wake(&mut self, runtime: &Runtime, cx: &mut TestAppContext) -> u64 {
        cx.update(|cx| AppState::wake_computer(self.state.clone(), cx));
        pump(runtime, cx);
        let request = self.request(methods::CLOUD_ENVIRONMENT);
        assert_eq!(request.params["interactiveResume"], true);
        request.id
    }

    fn bootstrap(&mut self, runtime: &Runtime, cx: &mut TestAppContext) -> ClientFrame {
        let wake = self.wake(runtime, cx);
        self.controller.item(wake, json!({"state":"ready"}));
        pump(runtime, cx);
        let auth = self.request(methods::CLOUD_ACCOUNT_STATUS);
        self.controller
            .item(auth.id, json!({"user":{"id":"owner"}}));
        pump(runtime, cx);
        let connect = self.request(methods::CLOUD_ENVIRONMENT);
        assert_eq!(connect.params["interactiveResume"], false);
        self.controller
            .item(connect.id, json!({"state":"ready","epoch":1}));
        pump(runtime, cx);
        self.request(methods::ENGINE_INFO)
    }

    fn identify(&self, request: &ClientFrame) {
        self.controller.item(
            request.id,
            json!({
                "id": request.params["requestId"],
                "ok": EngineInfo {
                    profile_id: None,
                    device_id: "dev".into(),
            device_name: None,
                    workspace_scope: WorkspaceScope::Local,
                    cursor_sdk_version: None,
                    capabilities: vec![zuse_protocol::capabilities::MESSAGE_QUEUE_V1.into()],
                }
            }),
        );
        self.controller.end(request.id);
    }
}

#[gpui::test]
fn wake_uses_the_replacement_controller_and_delivers_fresh_watch_frames(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _entered = runtime.enter();
    let mut fixture = WakeFixture::new(&runtime, cx);
    let (mut sleeping, previous, _, _status) = remote();
    fixture
        .state
        .update(cx, |state, cx| state.attach_engine(previous, cx));
    pump(&runtime, cx);
    let project_watch = sleeping
        .requests()
        .into_iter()
        .find(|request| watch_key(request) == Some(zuse_protocol::project_creation::WATCH))
        .expect("the original attachment watches project creation");
    fixture.state.update(cx, |state, cx| {
        state.detach_cloud_conversation_execution(cx);
        state.watch_subagent_doc("subagent".into(), cx);
        state.connection =
            ConnectionStatus::Failed(zuse_engine::cloud::environment::PAUSED_MESSAGE.into());
    });
    pump(&runtime, cx);
    assert!(
        sleeping
            .frames()
            .iter()
            .any(|frame| frame.cancel && frame.id == project_watch.id)
    );
    let _ = fixture.controller.requests();
    let failed = fixture.wake(&runtime, cx);
    fixture.controller.item(
        failed,
        json!({"state":"failed", "message":"Wake interrupted"}),
    );
    pump(&runtime, cx);
    fixture.state.read_with(cx, |state, _| {
        assert!(state.computer_asleep());
        assert!(!state.connecting_now());
        assert!(state.computer_wake_error().is_some());
    });

    let identity = fixture.bootstrap(&runtime, cx);
    fixture.identify(&identity);
    pump(&runtime, cx);
    let watches = live_watches(&mut fixture.controller, false);
    deliver(&fixture.controller, &watches, "woken");
    pump(&runtime, cx);
    assert_frames(&fixture.state, cx, "woken", false);
    assert!(fixture.retired.requests().is_empty());
}

#[gpui::test]
fn late_wake_and_bootstrap_results_keep_the_newer_attachment(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _entered = runtime.enter();
    for late_bootstrap in [false, true] {
        let mut fixture = WakeFixture::new(&runtime, cx);
        fixture.state.update(cx, |state, cx| {
            state.watch_subagent_doc("subagent".into(), cx)
        });
        let (wake, identity) = if late_bootstrap {
            (None, Some(fixture.bootstrap(&runtime, cx)))
        } else {
            (Some(fixture.wake(&runtime, cx)), None)
        };
        let (mut newer, handle, _, _status) = remote();
        fixture
            .state
            .update(cx, |state, cx| state.attach_engine(handle.clone(), cx));
        pump(&runtime, cx);
        let watches = live_watches(&mut newer, true);
        deliver(&newer, &watches, "current");
        pump(&runtime, cx);
        let _ = fixture.controller.requests();

        if let Some(wake) = wake {
            fixture.controller.item(wake, json!({"state":"ready"}));
        }
        if let Some(identity) = identity {
            fixture.identify(&identity);
        }
        pump(&runtime, cx);
        assert!(
            fixture.controller.requests().is_empty(),
            "late completion opened stale requests"
        );
        assert_frames(&fixture.state, cx, "current", true);
        fixture.state.read_with(cx, |state, _| {
            assert!(
                state
                    .engine()
                    .is_some_and(|engine| engine.same_connection(&handle))
            );
            assert!(!state.connecting_now());
        });
    }
}
