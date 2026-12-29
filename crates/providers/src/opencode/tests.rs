use super::*;

#[derive(Clone, Copy)]
enum NativeCommandReply {
    Http404,
    Disconnect,
    DelayedHttp404,
}

/// Real HTTP/SSE transport with explicitly ordered turn events. No provider or
/// installed CLI is involved, so duplicate completion frames are reproducible.
struct TurnWire {
    bus: mpsc::UnboundedSender<Value>,
    posts: Arc<std::sync::Mutex<Vec<(String, Value)>>>,
    requests: mpsc::UnboundedReceiver<String>,
    events: mpsc::Receiver<Result<AgentEvent, HarnessError>>,
    interrupt: tokio_util::sync::CancellationToken,
    steering: Option<mpsc::Sender<crate::SteerMessage>>,
    polls: Arc<std::sync::atomic::AtomicUsize>,
    input_count: Arc<std::sync::atomic::AtomicUsize>,
    command_failure_release: Option<tokio::sync::oneshot::Sender<()>>,
    server: tokio::task::JoinHandle<()>,
    run: tokio::task::JoinHandle<()>,
}

impl Drop for TurnWire {
    fn drop(&mut self) {
        self.interrupt.cancel();
        self.run.abort();
        self.server.abort();
    }
}

impl TurnWire {
    async fn start(queued: bool) -> Self {
        Self::start_proto(queued, false).await
    }

    /// `v2` serves the 2.x wire (`/api/*` routes, `{data}` wrappers,
    /// version-bearing `/api/health`); otherwise the 1.18 one.
    async fn start_proto(queued: bool, v2: bool) -> Self {
        Self::start_policy(queued, v2, true, None).await
    }

    async fn start_policy(
        queued: bool,
        v2: bool,
        auto_approve: bool,
        answer: Option<bool>,
    ) -> Self {
        Self::start_config(queued, v2, auto_approve, answer, "2.0.3", json!({}), false).await
    }

    async fn start_config(
        queued: bool,
        v2: bool,
        auto_approve: bool,
        answer: Option<bool>,
        version: &'static str,
        overrides: Value,
        command_failure: bool,
    ) -> Self {
        Self::start_fixture(
            queued,
            v2,
            auto_approve,
            answer,
            version,
            overrides,
            command_failure,
            None,
        )
        .await
    }

    async fn start_fixture(
        queued: bool,
        v2: bool,
        auto_approve: bool,
        answer: Option<bool>,
        version: &'static str,
        overrides: Value,
        command_failure: bool,
        native_command_reply: Option<NativeCommandReply>,
    ) -> Self {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut overrides = overrides;
        let dropped_input = overrides
            .as_object_mut()
            .unwrap()
            .remove("fixtureDroppedInput")
            .and_then(|value| value.as_bool())
            .unwrap_or(false);
        let reject_permissions = overrides
            .as_object_mut()
            .unwrap()
            .remove("fixtureRejectPermissions")
            .and_then(|value| value.as_bool())
            .unwrap_or(false);
        let input_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count_inputs = input_count.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (bus, bus_rx) = mpsc::unbounded_channel::<Value>();
        let bus_rx = Arc::new(tokio::sync::Mutex::new(Some(bus_rx)));
        let (request_tx, requests) = mpsc::unbounded_channel();
        let posts = Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorded = posts.clone();
        let hold_prompt = overrides["holdPrompt"].as_bool().unwrap_or(false);
        let busy_polls = overrides["busyPolls"].as_u64().unwrap_or(0) as usize;
        let polls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let server_polls = polls.clone();
        let (command_failure_release, command_failure_wait) = tokio::sync::oneshot::channel();
        let command_failure_wait = Arc::new(tokio::sync::Mutex::new(Some(command_failure_wait)));
        let server = tokio::spawn(async move {
            let mut connections = tokio::task::JoinSet::new();
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let bus_rx = bus_rx.clone();
                let request_tx = request_tx.clone();
                let recorded = recorded.clone();
                let polls = server_polls.clone();
                let command_failure_wait = command_failure_wait.clone();
                connections.spawn(async move {
                    let mut request = Vec::new();
                    let mut buf = [0; 4096];
                    let header_end = loop {
                        let n = socket.read(&mut buf).await.unwrap();
                        if n == 0 { return; }
                        request.extend_from_slice(&buf[..n]);
                        if let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                            break end + 4;
                        }
                    };
                    let header = String::from_utf8_lossy(&request[..header_end]);
                    let is_post = header.starts_with("POST ");
                    let is_patch = header.starts_with("PATCH ");
                    let path = header.lines().next().unwrap().split_whitespace().nth(1).unwrap().to_owned();
                    let length = header.lines().find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length").then(|| value.trim().parse::<usize>().unwrap())
                    }).unwrap_or(0);
                    while request.len() < header_end + length {
                        let n = socket.read(&mut buf).await.unwrap();
                        if n == 0 { return; }
                        request.extend_from_slice(&buf[..n]);
                    }
                    if is_post || is_patch { recorded.lock().unwrap().push((path.clone(), serde_json::from_slice(&request[header_end..header_end+length]).unwrap_or(Value::Null))); }
                    if reject_permissions && is_patch {
                        let body = "permission update refused";
                        socket.write_all(format!("HTTP/1.1 409 Conflict\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
                        return;
                    }
                    if path == "/global/event" || path == "/api/event" {
                        socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n: connected\n\n").await.unwrap();
                        let mut events = bus_rx.lock().await.take().unwrap();
                        while let Some(event) = events.recv().await {
                            if socket.write_all(format!("data: {event}\n\n").as_bytes()).await.is_err() { break; }
                        }
                        return;
                    }
                    if command_failure && is_post && path.ends_with("/command") {
                        socket.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 12\r\nConnection: close\r\n\r\nbad command!").await.unwrap();
                        return;
                    }
                    if hold_prompt && (path.ends_with("/prompt_async") || path.ends_with("/prompt")) {
                        let _ = request_tx.send(path);
                        std::future::pending::<()>().await;
                        return;
                    }
                    if path == "/session/status" || path == "/api/session/active" {
                        let count = polls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        let body = if count < busy_polls { r#"{"fixture":{"type":"busy"}}"# } else { r#"{"fixture":{"type":"idle"}}"# };
                        socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
                        return;
                    }
                    let health = json!({"version": version}).to_string();
                    if native_command_reply.is_some() && is_post && path == "/session/fixture/command" {
                        let _ = request_tx.send(path.clone());
                        match native_command_reply.expect("native command fixture configured") {
                            NativeCommandReply::Disconnect => return,
                            NativeCommandReply::DelayedHttp404 => {
                                if let Some(wait) = command_failure_wait.lock().await.take() {
                                    let _ = wait.await;
                                }
                            }
                            NativeCommandReply::Http404 => {}
                        }
                        let body = r#"{"error":"command removed"}"#;
                        socket
                            .write_all(
                                format!(
                                    "HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                    body.len()
                                )
                                .as_bytes(),
                            )
                            .await
                            .unwrap();
                        return;
                    }
                    let missing_resume = path == "/session/missing" || path == "/api/session/missing";
                    let (status, body) = if missing_resume {
                        ("404 Not Found", r#"{"error":"missing"}"#)
                    } else if v2 {
                        match path.as_str() {
                            "/api/health" => ("200 OK", health.as_str()),
                            "/api/session" => ("200 OK", r#"{"data":{"id":"fixture"}}"#),
                            // Non-empty: the catalog-sync retry loop must not stall tests.
                            "/api/command" => ("200 OK", r#"{"data":[{"name":"init","description":"Create AGENTS.md"},{"name":"goal","description":"Keep working until an objective is met"}]}"#),
                            // Non-empty: the catalog-sync retry loop must not stall tests.
                            "/api/model" => ("200 OK", r#"{"data":[{"providerID":"opencode","id":"muse","name":"Muse","limit":{"context":1000},"variants":[{"id":"low"}],"enabled":true},{"providerID":"opencode","id":"long-context","name":"Long Context","limit":{"context":2000},"enabled":true}]}"#),
                            _ => ("200 OK", "{}"),
                        }
                    } else {
                        match path.as_str() {
                            "/global/health" => ("200 OK", r#"{"healthy":true,"version":"1.18.31"}"#),
                            "/session" => ("200 OK", r#"{"id":"fixture"}"#),
                            "/command" => (
                                "200 OK",
                                if native_command_reply.is_some() {
                                    r#"[{"name":"project-review","description":"Review"}]"#
                                } else {
                                    "[]"
                                },
                            ),
                            _ => ("200 OK", "{}"),
                        }
                    };
                    socket.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
                    if path.ends_with("/prompt_async")
                        || path.ends_with("/prompt")
                        || path.ends_with("/abort")
                        || path.ends_with("/interrupt")
                        || path == "/api/model"
                    {
                        let _ = request_tx.send(path);
                    }
                });
            }
        });
        let (event_tx, events) = mpsc::channel(64);
        let (steer_tx, steering) = mpsc::channel(4);
        if queued {
            steer_tx
                .send(crate::SteerMessage {
                    prompt: "second".into(),
                    message_id: None,
                    attachments: Vec::new(),
                    config: None,
                })
                .await
                .unwrap();
        }
        let retained_steering = overrides["keepSteering"]
            .as_bool()
            .unwrap_or(false)
            .then_some(steer_tx);
        let interrupt = tokio_util::sync::CancellationToken::new();
        let mut request = json!({"prompt": if native_command_reply.is_some() { "/project-review" } else { "first" }, "cwd":"", "sandbox":"danger-full-access", "autoApprove": auto_approve, "model": if v2 { Some("opencode/muse") } else { None }, "reasoning": "low"});
        request
            .as_object_mut()
            .unwrap()
            .extend(overrides.as_object().unwrap().clone());
        let run = tokio::spawn(run_session(Session {
            server: Server::attached(base),
            event_tx,
            controls: RunControls {
                realtime: None,
                execution_lease: None,
                request_input: Box::new(move |questions| {
                    count_inputs.fetch_add(questions.len(), std::sync::atomic::Ordering::SeqCst);
                    let (tx, rx) = tokio::sync::oneshot::channel();
                    if dropped_input {
                        return rx;
                    }
                    let answer = answer.expect("fixture must not ask for input");
                    let _ = tx.send(
                        questions
                            .into_iter()
                            .map(|q| UserInputAnswer {
                                question_id: q.id,
                                labels: vec![if answer { "Yes" } else { "No" }.into()],
                                attachments: Vec::new(),
                            })
                            .collect(),
                    );
                    rx
                }),
                steering,
                interrupt: interrupt.clone(),
                turn: Default::default(),
            },
            request: serde_json::from_value(request).unwrap(),
            interrupt_grace: Duration::from_secs(2),
            kill_grace: Duration::from_millis(50),
            known_commands: Some(vec![SlashCommand {
                name: if native_command_reply.is_some() {
                    "project-review"
                } else {
                    "test"
                }
                .into(),
                description: String::new(),
                input_hint: None,
            }]),
            initial_native_command_selected: native_command_reply.is_some(),
        }));
        Self {
            bus,
            posts,
            requests,
            events,
            interrupt,
            steering: retained_steering,
            polls,
            input_count,
            command_failure_release: matches!(
                native_command_reply,
                Some(NativeCommandReply::DelayedHttp404)
            )
            .then_some(command_failure_release),
            server,
            run,
        }
    }

    /// Requests whose relative order the fixture's concurrent HTTP handlers
    /// do not preserve.
    async fn requests_any_order(&mut self, suffixes: &[&str]) {
        let mut seen = Vec::new();
        for _ in suffixes {
            seen.push(
                tokio::time::timeout(Duration::from_secs(5), self.requests.recv())
                    .await
                    .unwrap()
                    .unwrap(),
            );
        }
        for suffix in suffixes {
            assert!(
                seen.iter().any(|path| path.ends_with(suffix)),
                "missing {suffix}: {seen:?}"
            );
        }
    }

    async fn request(&mut self, suffix: &str) {
        let path = tokio::time::timeout(Duration::from_secs(5), self.requests.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(path.ends_with(suffix), "unexpected request: {path}");
    }

    async fn posted(&self, suffix: &str) -> Value {
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Some((_, body)) = self
                    .posts
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|(path, _)| path.ends_with(suffix))
                {
                    return body.clone();
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("expected HTTP reply")
    }

    fn status(&self, status: &str) {
        self.bus.send(json!({"type":"session.status", "properties":{"sessionID":"fixture", "status":{"type":status}}})).unwrap();
    }

    fn idle(&self) {
        self.bus
            .send(json!({"type":"session.idle", "properties":{"sessionID":"fixture"}}))
            .unwrap();
    }

    /// Push one raw 2.x `/api/event` frame (normalized in the real
    /// stream_bus, not here).
    fn v2(&self, kind: &str, data: Value) {
        self.bus
            .send(json!({"id": format!("evt_{kind}"), "type": kind, "data": data}))
            .unwrap();
    }

    async fn done(&mut self) -> (DoneStatus, String) {
        tokio::time::timeout(Duration::from_secs(5), async {
            let mut text = String::new();
            loop {
                match self.events.recv().await.unwrap().unwrap() {
                    AgentEvent::TextDelta { text: delta } => text.push_str(&delta),
                    AgentEvent::Done { status, .. } => return (status, text),
                    _ => {}
                }
            }
        })
        .await
        .unwrap()
    }
}

#[tokio::test]
async fn queued_turn_ignores_previous_turn_duplicate_idle() {
    for status_first in [true, false] {
        let mut wire = TurnWire::start(true).await;
        // The queued steer preempts the generation at once.
        wire.requests_any_order(&["/prompt_async", "/abort"]).await;
        wire.status("busy");
        // Both completion encodings belong to the first turn. The first frame
        // submits the queued prompt; the second must not finish that new turn.
        if status_first {
            wire.status("idle");
            wire.idle();
        } else {
            wire.idle();
            wire.status("idle");
        }
        wire.request("/prompt_async").await;
        wire.status("busy");
        wire.bus.send(json!({"type":"message.updated", "properties":{"info":{"id":"answer", "sessionID":"fixture", "role":"assistant"}}})).unwrap();
        wire.bus.send(json!({"type":"message.part.updated", "properties":{"part":{"id":"text", "messageID":"answer", "sessionID":"fixture", "type":"text", "text":"SECOND_OK"}}})).unwrap();
        wire.status("idle");
        let (status, text) = wire.done().await;
        assert_eq!(status, DoneStatus::Completed);
        assert_eq!(
            text, "SECOND_OK",
            "queued turn was completed before its response"
        );
    }
}

#[tokio::test]
async fn v2_wire_streams_text_and_settles_on_execution_success() {
    let mut wire = TurnWire::start_proto(false, true).await;
    wire.request("/api/model").await;
    wire.request("/prompt").await;
    wire.v2("session.execution.started", json!({"sessionID": "fixture"}));
    wire.v2(
        "session.step.started",
        json!({
            "sessionID": "fixture",
            "assistantMessageID": "msg_a",
            "model": {"id": "muse", "providerID": "opencode", "variant": "low"},
        }),
    );
    wire.v2(
        "session.text.started",
        json!({
            "sessionID": "fixture", "assistantMessageID": "msg_a", "ordinal": 0
        }),
    );
    wire.v2(
        "session.text.delta",
        json!({
            "sessionID": "fixture", "assistantMessageID": "msg_a", "ordinal": 0,
            "delta": "PONG"
        }),
    );
    wire.v2(
        "session.text.ended",
        json!({
            "sessionID": "fixture", "assistantMessageID": "msg_a", "ordinal": 0,
            "text": "PONG"
        }),
    );
    // Each step reports its own tokens; `session.usage.updated` follows with
    // the cumulative session totals, which must not read as occupancy.
    let step = |wire: &TurnWire, message: &str, model: &str, tokens: Value, cumulative: Value| {
        wire.v2(
            "session.step.started",
            json!({
                "sessionID": "fixture",
                "assistantMessageID": message,
                "model": {"id": model, "providerID": "opencode"},
            }),
        );
        wire.v2(
            "session.step.ended",
            json!({
                "sessionID": "fixture", "assistantMessageID": message,
                "finish": "stop", "cost": 0, "tokens": tokens,
            }),
        );
        wire.v2(
            "session.usage.updated",
            json!({"sessionID": "fixture", "cost": 0, "tokens": cumulative}),
        );
    };
    wire.v2(
        "session.step.ended",
        json!({
            "sessionID": "fixture", "assistantMessageID": "msg_a",
            "finish": "stop", "cost": 0,
            "tokens": {"input": 10, "output": 2, "reasoning": 0,
                       "cache": {"read": 0, "write": 0}}
        }),
    );
    wire.v2(
        "session.usage.updated",
        json!({
            "sessionID": "fixture", "cost": 0,
            "tokens": {"input": 10, "output": 2, "reasoning": 0,
                       "cache": {"read": 0, "write": 0}}
        }),
    );
    // A model switch resolves the new model's advertised window.
    step(
        &wire,
        "msg_b",
        "long-context",
        json!({"input": 20, "output": 3, "reasoning": 0, "cache": {"read": 5, "write": 0}}),
        json!({"input": 30, "output": 5, "reasoning": 0, "cache": {"read": 5, "write": 0}}),
    );
    // A step without reported usage is not an empty context.
    step(
        &wire,
        "msg_c",
        "long-context",
        json!({"input": 0, "output": 0, "reasoning": 0, "cache": {"read": 0, "write": 0}}),
        json!({"input": 30, "output": 5, "reasoning": 0, "cache": {"read": 5, "write": 0}}),
    );
    // After compaction the next prompt is smaller; the totals keep climbing.
    step(
        &wire,
        "msg_d",
        "long-context",
        json!({"input": 4, "output": 1, "reasoning": 0, "cache": {"read": 0, "write": 0}}),
        json!({"input": 34, "output": 6, "reasoning": 0, "cache": {"read": 5, "write": 0}}),
    );
    wire.v2(
        "session.execution.succeeded",
        json!({"sessionID": "fixture"}),
    );

    let (status, text, usage, context_usage) =
        tokio::time::timeout(Duration::from_secs(5), async {
            let mut text = String::new();
            let mut usage = None;
            let mut context_usage = Vec::new();
            loop {
                match wire.events.recv().await.unwrap().unwrap() {
                    AgentEvent::TextDelta { text: delta } => text.push_str(&delta),
                    AgentEvent::Usage {
                        input_tokens,
                        output_tokens,
                    } => {
                        usage = Some((input_tokens, output_tokens));
                    }
                    AgentEvent::ContextUsage { tokens, window } => {
                        context_usage.push((tokens, window));
                    }
                    AgentEvent::Done { status, .. } => {
                        return (status, text, usage, context_usage);
                    }
                    _ => {}
                }
            }
        })
        .await
        .unwrap();
    assert_eq!(status, DoneStatus::Completed);
    assert_eq!(text, "PONG");
    assert_eq!(usage, Some((4, 1)));
    assert_eq!(
        context_usage,
        vec![
            (Some(12), Some(1000)),
            (Some(28), Some(2000)),
            (Some(5), Some(2000)),
        ]
    );
}

#[tokio::test]
async fn v2_wire_tool_frames_open_and_resolve_chips() {
    let mut wire = TurnWire::start_proto(false, true).await;
    wire.request("/api/model").await;
    wire.request("/prompt").await;
    wire.v2("session.execution.started", json!({"sessionID": "fixture"}));
    wire.v2(
        "session.step.started",
        json!({
            "sessionID": "fixture", "assistantMessageID": "msg_a"
        }),
    );
    wire.v2(
        "session.tool.input.started",
        json!({
            "sessionID": "fixture", "assistantMessageID": "msg_a",
            "id": "call_1", "name": "read"
        }),
    );
    wire.v2(
        "session.tool.called",
        json!({
            "sessionID": "fixture", "assistantMessageID": "msg_a",
            "id": "call_1", "input": {"path": "/tmp/oc2x-probe/note.txt"}
        }),
    );
    wire.v2(
        "session.tool.success",
        json!({
            "sessionID": "fixture", "assistantMessageID": "msg_a",
            "id": "call_1",
            "content": [{"type": "text", "text": "1: The secret word is BANANA42"}]
        }),
    );
    wire.v2(
        "session.execution.succeeded",
        json!({"sessionID": "fixture"}),
    );

    let (status, calls, results) = tokio::time::timeout(Duration::from_secs(5), async {
        let mut calls = Vec::new();
        let mut results = Vec::new();
        loop {
            match wire.events.recv().await.unwrap().unwrap() {
                AgentEvent::ToolCall { id, call } => calls.push((id, call)),
                AgentEvent::ToolResult { id, output, .. } => results.push((id, output)),
                AgentEvent::Done { status, .. } => return (status, calls, results),
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(status, DoneStatus::Completed);
    assert_eq!(
        calls,
        vec![(
            "fixture:msg_a:call_1".to_owned(),
            ToolCall::ReadFile {
                path: "/tmp/oc2x-probe/note.txt".to_owned()
            }
        )]
    );
    assert_eq!(
        results,
        vec![(
            "fixture:msg_a:call_1".to_owned(),
            Some("1: The secret word is BANANA42".to_owned())
        )]
    );
}

#[tokio::test]
async fn v2_execution_failure_and_interrupt_settle_the_turn() {
    let mut wire = TurnWire::start_proto(false, true).await;
    wire.request("/api/model").await;
    wire.request("/prompt").await;
    wire.v2("session.execution.started", json!({"sessionID": "fixture"}));
    wire.v2(
        "session.execution.failed",
        json!({"sessionID": "fixture", "error": {"type": "provider.auth", "message": ""}}),
    );
    let (status, error) = tokio::time::timeout(Duration::from_secs(5), async {
        let mut error = None;
        loop {
            match wire.events.recv().await.unwrap().unwrap() {
                AgentEvent::Error { message } => error = Some(message),
                AgentEvent::Done {
                    status, error: e, ..
                } => return (status, e.or(error)),
                _ => {}
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(status, DoneStatus::Errored);
    assert!(error.unwrap().contains("provider.auth"));

    let mut wire = TurnWire::start_proto(false, true).await;
    wire.request("/api/model").await;
    wire.request("/prompt").await;
    wire.v2("session.execution.started", json!({"sessionID": "fixture"}));
    wire.interrupt.cancel();
    wire.request("/interrupt").await;
    wire.v2(
        "session.execution.interrupted",
        json!({"sessionID": "fixture", "reason": "user"}),
    );
    assert_eq!(wire.done().await.0, DoneStatus::Interrupted);
}

async fn read_http_request_headers(socket: &mut tokio::net::TcpStream) {
    use tokio::io::AsyncReadExt;
    let mut headers = Vec::new();
    while !headers.ends_with(b"\r\n\r\n") {
        headers.push(socket.read_u8().await.unwrap());
        assert!(headers.len() <= 8192, "unexpectedly large request headers");
    }
}

/// The loopback `opencode serve` gets our Basic-auth password on every call,
/// so a system/env proxy must never see that traffic.
#[test]
fn http_client_never_proxies_the_loopback_server() {
    const NAME: &str = "opencode::tests::http_client_never_proxies_the_loopback_server";
    const CHILD: &str = "ZUSE_OPENCODE_PROXY_PROBE";
    if std::env::var_os(CHILD).is_none() {
        // reqwest reads the proxy from the environment, and mutating it here
        // would race sibling tests, so run the body in a child process.
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([NAME, "--exact", "--test-threads=1"])
            .env(CHILD, "1")
            .env("HTTP_PROXY", "http://127.0.0.1:1")
            .env("http_proxy", "http://127.0.0.1:1")
            .env_remove("NO_PROXY")
            .env_remove("no_proxy")
            .env_remove("REQUEST_METHOD")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "child probe failed:\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        use tokio::io::AsyncWriteExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/global/health", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            read_http_request_headers(&mut socket).await;
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n")
                .await
                .unwrap();
        });
        // Control: a default client does route loopback through the dead
        // proxy, so this test cannot pass vacuously.
        assert!(reqwest::Client::new().get(&url).send().await.is_err());
        let response = http_client()
            .get(&url)
            .send()
            .await
            .expect("opencode client must reach loopback directly");
        assert!(response.status().is_success());
    });
}

use serde_json::json;

fn feed_with_assistant(message: &str) -> SessionFeed {
    let mut feed = SessionFeed::default();
    feed.assistant_messages.insert(message.into(), true);
    feed
}

#[test]
fn main_feed_user_text_is_the_prompt_echo_and_never_renders() {
    let mut feed = SessionFeed::default();
    feed.assistant_messages.insert("msg_u".into(), false);
    let part = json!({
        "id": "prt_u", "messageID": "msg_u", "sessionID": "ses_1",
        "type": "text", "text": "the prompt",
    });
    assert!(part_snapshot_events(&mut feed, &part, true, None).is_empty());
    // On a CHILD feed the same shape is the message INTO the child.
    let mut child = SessionFeed::default();
    child.assistant_messages.insert("msg_u".into(), false);
    let events = part_snapshot_events(&mut child, &part, false, None);
    assert!(matches!(
        events.as_slice(),
        [AgentEvent::UserMessage { text }] if text == "the prompt"
    ));
    // Re-delivered snapshots don't double the entry.
    assert!(part_snapshot_events(&mut child, &part, false, None).is_empty());
}

#[test]
fn tool_parts_open_and_resolve_once() {
    let mut feed = feed_with_assistant("msg_a");
    let running = json!({
        "id": "prt_t", "messageID": "msg_a", "sessionID": "ses_1",
        "type": "tool", "tool": "bash", "callID": "call-1",
        "state": {"status": "running", "input": {"command": "echo ok"}},
    });
    let events = part_snapshot_events(&mut feed, &running, true, None);
    assert!(matches!(
        events.as_slice(),
        [AgentEvent::ToolCall { id, call: ToolCall::Exec { command } }]
            if id == "call-1" && command == "echo ok"
    ));
    assert!(part_snapshot_events(&mut feed, &running, true, None).is_empty());
    let done = json!({
        "id": "prt_t", "messageID": "msg_a", "sessionID": "ses_1",
        "type": "tool", "tool": "bash", "callID": "call-1",
        "state": {"status": "completed", "input": {"command": "echo ok"}, "output": "ok\n"},
    });
    let events = part_snapshot_events(&mut feed, &done, true, None);
    assert!(matches!(
        events.as_slice(),
        [AgentEvent::ToolResult { id, is_error: false, output: Some(o), .. }]
            if id == "call-1" && o == "ok\n"
    ));
}

#[test]
fn task_spawn_registers_child_by_metadata_and_completion_settles() {
    for name in ["task", "subagent"] {
        let mut feed = feed_with_assistant("msg_a");
        let mut children = HashMap::new();
        let mut pending = VecDeque::new();
        let mut unbound = HashMap::new();
        let running = json!({
            "id": "prt_task", "messageID": "msg_a", "sessionID": "ses_parent",
            "type": "tool", "tool": name,
            "state": {
                "status": "running",
                "input": {"description": "Scan crates", "prompt": "scan", "subagent_type": "general"},
                "metadata": {"sessionId": "ses_child", "parentSessionId": "ses_parent"},
            },
        });
        let events = part_snapshot_events(
            &mut feed,
            &running,
            true,
            Some((&mut children, &mut pending, &mut unbound)),
        );
        // Genus-gated spawn naming, keyed by the PART id.
        assert!(matches!(
            events.as_slice(),
            [AgentEvent::ToolCall { id, call: ToolCall::Unknown { name, .. } }]
                if id == "prt_task" && name == "Agent: Scan crates"
        ));
        let child = children.get("ses_child").expect("bound child");
        assert_eq!(child.parent_tool_use_id, "prt_task");

        let completed = json!({
            "id": "prt_task", "messageID": "msg_a", "sessionID": "ses_parent",
            "type": "tool", "tool": name,
            "state": {
                "status": "completed",
                "input": {"description": "Scan crates"},
                "output": "<task_result>done</task_result>",
                "metadata": {"sessionId": "ses_child"},
            },
        });
        assert_eq!(
            task_completion(&completed),
            Some(("ses_child".to_owned(), false))
        );
    }
}

#[test]
fn v2_frames_normalize_to_v1_payloads() {
    let mut tools = HashMap::new();
    // Lifecycle: busy on start, idle on the terminal frames.
    let out = normalize_v2_frame(
        json!({"id":"evt_1","type":"session.execution.started","data":{"sessionID":"ses_1"}}),
        &mut tools,
    );
    assert_eq!(
        out,
        vec![json!({"type":"session.status","properties":{
            "sessionID":"ses_1","status":{"type":"busy"}}})]
    );
    for kind in [
        "session.execution.succeeded",
        "session.execution.interrupted",
    ] {
        let out = normalize_v2_frame(
            json!({"id":"evt_2","type":kind,"data":{"sessionID":"ses_1"}}),
            &mut tools,
        );
        assert_eq!(
            out,
            vec![
                json!({"type":if kind == "session.execution.interrupted" { "session.interrupted" } else { "session.idle" },"properties":{"sessionID":"ses_1"}})
            ]
        );
    }
    // Terminal failure = error chip + idle (both shapes captured live).
    let out = normalize_v2_frame(
        json!({"id":"evt_3","type":"session.execution.failed","data":{
            "sessionID":"ses_1","error":{"type":"provider.auth","message":""}}}),
        &mut tools,
    );
    assert_eq!(out.len(), 2);
    // Empty message (live shape) falls back to the error type.
    assert_eq!(
        out[0],
        json!({"type":"session.error","properties":{
            "sessionID":"ses_1",
            "error":{"name":"provider.auth","data":{"message":"provider.auth"}}}}),
    );
    // The interrupt's step-level echo is NOT a provider error.
    assert!(
        normalize_v2_frame(
            json!({"id":"evt_4","type":"session.step.failed","data":{
            "sessionID":"ses_1","error":{"type":"aborted","message":"Step interrupted"}}}),
            &mut tools,
        )
        .is_empty()
    );
    // Streaming: the step registers its assistant message, then text flows
    // as a part delta keyed by message + kind + ordinal.
    let out = normalize_v2_frame(
        json!({"id":"evt_5","type":"session.step.started","data":{
            "sessionID":"ses_1","assistantMessageID":"msg_a"}}),
        &mut tools,
    );
    assert_eq!(
        out,
        vec![json!({"type":"message.updated","properties":{
            "info":{"sessionID":"ses_1","id":"msg_a","role":"assistant"}}})]
    );
    let out = normalize_v2_frame(
        json!({"id":"evt_6","type":"session.text.delta","data":{
            "sessionID":"ses_1","assistantMessageID":"msg_a","ordinal":0,"delta":"hi"}}),
        &mut tools,
    );
    assert_eq!(
        out,
        vec![json!({"type":"message.part.delta","properties":{
            "sessionID":"ses_1","messageID":"msg_a","partID":"msg_a:t0",
            "field":"text","delta":"hi"}})]
    );
    // A tool: the NAME rides input.started; later frames carry only ids.
    normalize_v2_frame(
        json!({"id":"evt_7","type":"session.tool.input.started","data":{
            "sessionID":"ses_1","assistantMessageID":"msg_a","id":"call_1","name":"read"}}),
        &mut tools,
    );
    let out = normalize_v2_frame(
        json!({"id":"evt_8","type":"session.tool.called","data":{
            "sessionID":"ses_1","assistantMessageID":"msg_a","id":"call_1",
            "input":{"path":"/tmp/x"}}}),
        &mut tools,
    );
    assert_eq!(
        out,
        vec![json!({"type":"message.part.updated","properties":{"part":{
            "sessionID":"ses_1","messageID":"msg_a","id":"ses_1:msg_a:call_1","callID":"ses_1:msg_a:call_1",
            "type":"tool","tool":"read",
            "state":{"status":"running","input":{"path":"/tmp/x"}}}}})]
    );
    // A step's own usage reaches the engine as an assistant message.updated.
    let out = normalize_v2_frame(
        json!({"id":"evt_9","type":"session.step.ended","data":{
            "sessionID":"ses_1","assistantMessageID":"msg_a","finish":"stop","cost":0,
            "tokens":{"input":10,"output":2,"reasoning":0,"cache":{"read":0,"write":0}}}}),
        &mut tools,
    );
    assert_eq!(
        out,
        vec![json!({"type":"message.updated","properties":{
            "info":{"sessionID":"ses_1","id":"usage","role":"assistant",
                    "tokens":{"input":10,"output":2,"reasoning":0,
                              "cache":{"read":0,"write":0}}}}})]
    );
    // Cumulative session totals are spend, not occupancy; malformed step
    // usage is dropped.
    for data in [
        json!({"id":"evt_10","type":"session.usage.updated","data":{
            "sessionID":"ses_1","cost":0,"tokens":{"input":10,"output":2}}}),
        json!({"id":"evt_11","type":"session.step.ended","data":{
            "sessionID":"ses_1","assistantMessageID":"msg_a","tokens":"12"}}),
        json!({"id":"evt_11","type":"session.step.ended","data":{
            "sessionID":"ses_1","assistantMessageID":"msg_a"}}),
    ] {
        assert_eq!(normalize_v2_frame(data, &mut tools), Vec::<Value>::new());
    }
    // step.ended omits model identity; the session's latest step supplies
    // it so the context window resolves downstream.
    let mut session_models = HashMap::new();
    let step = normalize_v2_frame_with_session_models(
        json!({"id":"evt_12","type":"session.step.started","data":{
            "sessionID":"ses_2","assistantMessageID":"msg_b",
            "model":{"id":"long-context","providerID":"opencode"}}}),
        &mut tools,
        &mut session_models,
    );
    assert_eq!(step.len(), 1);
    let out = normalize_v2_frame_with_session_models(
        json!({"id":"evt_13","type":"session.step.ended","data":{
            "sessionID":"ses_2","assistantMessageID":"msg_b","finish":"stop","cost":0,
            "tokens":{"input":1,"output":2}}}),
        &mut tools,
        &mut session_models,
    );
    assert_eq!(
        out,
        vec![json!({"type":"message.updated","properties":{
            "info":{"sessionID":"ses_2","id":"usage","role":"assistant",
                    "tokens":{"input":1,"output":2},
                    "providerID":"opencode","modelID":"long-context"}}})]
    );
    // A malformed model leaves the cached one in place.
    for model in [
        json!(null),
        json!("opencode/muse"),
        json!({"id":"", "providerID":"opencode"}),
    ] {
        normalize_v2_frame_with_session_models(
            json!({"id":"evt_14","type":"session.step.started","data":{
                "sessionID":"ses_2","assistantMessageID":"msg_c","model":model}}),
            &mut tools,
            &mut session_models,
        );
    }
    assert_eq!(
        session_models.get("ses_2").map(|m| m.model_id.as_str()),
        Some("long-context")
    );
    // The permission ask keeps its 1.x name on 2.x (observed live when a
    // tool reaches outside the workspace); the auto-approver replies.
    let out = normalize_v2_frame(
        json!({"id":"evt_11","type":"permission.asked","data":{
            "id":"per_1","sessionID":"ses_1","action":"external_directory",
            "resources":["/tmp/*"]}}),
        &mut tools,
    );
    assert_eq!(
        out,
        vec![json!({"type":"permission.asked","properties":{
            "id":"per_1","sessionID":"ses_1","action":"external_directory","resources":["/tmp/*"]}})]
    );
    // Boilerplate frames (catalog sync etc.) drop.
    assert!(
        normalize_v2_frame(
            json!({"id":"evt_10","type":"catalog.updated","data":{}}),
            &mut tools,
        )
        .is_empty()
    );
}

#[tokio::test]
async fn permissions_stay_session_scoped_and_never_persist_grants() {
    for v2 in [false, true] {
        let mut wire = TurnWire::start_policy(false, v2, true, None).await;
        if v2 {
            wire.request("/api/model").await;
        }
        wire.request(if v2 { "/prompt" } else { "/prompt_async" })
            .await;
        let ask = |owner: Option<&str>, id: &str| {
            let mut data =
                json!({"id":id, "action":"external_directory", "resources":["/private/*"]});
            if let Some(owner) = owner {
                data["sessionID"] = json!(owner);
            }
            if v2 {
                json!({"type":"permission.asked", "data":data})
            } else {
                json!({"type":"permission.asked", "properties":data})
            }
        };
        wire.bus.send(ask(Some("foreign"), "foreign")).unwrap();
        wire.bus.send(ask(None, "missing")).unwrap();
        // Establish an owned child before its first permission request.
        wire.bus.send(if v2 {
            json!({"type":"session.created","data":{"sessionID":"child","parentID":"fixture"}})
        } else {
            json!({"type":"session.created","properties":{"info":{"id":"child","parentID":"fixture"}}})
        }).unwrap();
        wire.bus.send(ask(Some("child"), "child")).unwrap();
        wire.bus.send(ask(Some("fixture"), "own")).unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if wire
                    .posts
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|(p, _)| p.contains("permission"))
                    .count()
                    >= 2
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        let posts = wire.posts.lock().unwrap();
        let approvals: Vec<_> = posts
            .iter()
            .filter(|(p, _)| p.contains("permission"))
            .collect();
        assert_eq!(
            approvals.len(),
            2,
            "foreign or ownerless permission was answered"
        );
        for (path, body) in approvals {
            assert_eq!(body["reply"], "once");
            assert!(!path.contains("foreign") && !path.contains("missing"));
        }
    }
}

#[tokio::test]
async fn v2_model_selection_and_prompt_use_the_documented_bodies() {
    let mut wire = TurnWire::start_proto(false, true).await;
    wire.request("/api/model").await;
    wire.request("/prompt").await;
    let posts = wire.posts.lock().unwrap();
    assert_eq!(
        posts
            .iter()
            .find(|(p, _)| p == "/api/session/fixture/model")
            .unwrap()
            .1,
        json!({"model":{"providerID":"opencode","id":"muse","variant":"low"}})
    );
    assert_eq!(
        posts
            .iter()
            .find(|(p, _)| p == "/api/session/fixture/prompt")
            .unwrap()
            .1,
        json!({"text":"first","files":[]})
    );
}

#[test]
fn v2_command_bodies_follow_server_version() {
    for version in ["2.0.2", "2.0.3", "unknown"] {
        assert_eq!(
            command_body_v2(Some(&ServerVersion::parse(version)), "test", "args", &[]),
            json!({"command":"test","text":"args"})
        );
    }
    for version in ["2.0.4", "v2.0.11", "3.0.0"] {
        let version = ServerVersion::parse(version);
        assert_eq!(
            command_body_v2(Some(&version), "test", "args", &[]),
            json!({"name":"test","text":"args"})
        );
        let attachments = vec!["/workspace/image.png".into()];
        assert_eq!(
            command_body_v2(Some(&version), "test", "args", &attachments)["files"],
            prompt_body_v2("args", &attachments)["files"]
        );
    }
}

#[tokio::test]
async fn access_choices_apply_session_rules_and_route_permission_replies() {
    for (v2, version) in [
        (false, "1.18.31"),
        (true, "2.0.0"),
        (true, "2.0.3"),
        (true, "2.0.4"),
        (true, "2.0.11"),
    ] {
        for (sandbox, auto, answer, expected, count) in [
            ("workspace-write", true, Some(true), "once", 1),
            ("workspace-write", false, Some(false), "reject", 1),
            ("danger-full-access", true, None, "once", 0),
            ("danger-full-access", false, Some(false), "reject", 1),
            ("plan", true, None, "reject", 0),
        ] {
            let config = if sandbox == "plan" {
                json!({"sandbox":"danger-full-access","plan":true})
            } else {
                json!({"sandbox":sandbox})
            };
            let mut wire =
                TurnWire::start_config(false, v2, auto, answer, version, config, false).await;
            if v2 {
                wire.request("/api/model").await;
            }
            wire.request(if v2 { "/prompt" } else { "/prompt_async" })
                .await;
            let create = wire
                .posted(if v2 { "/api/session" } else { "/session" })
                .await;
            let field = if v2 { "permissions" } else { "permission" };
            let (action, resource, effect) = if v2 {
                ("action", "resource", "effect")
            } else {
                ("permission", "pattern", "action")
            };
            let rules = create[field].as_array().expect("session-scoped rule array");
            assert!(rules.iter().any(|rule| rule[action] == "*"
                && rule[resource] == "*"
                && rule[effect]
                    == if sandbox == "plan" {
                        "deny"
                    } else if sandbox == "danger-full-access" && auto {
                        "allow"
                    } else {
                        "ask"
                    }));
            assert!(
                rules
                    .iter()
                    .any(|rule| rule[action] == "read" && rule[effect] == "allow")
            );
            let properties = json!({"id":"access-check","sessionID":"fixture","action":"edit","resources":["/tmp/access.txt"]});
            if v2 {
                wire.v2("permission.asked", properties);
            } else {
                wire.bus
                    .send(json!({"type":"permission.asked","properties":properties}))
                    .unwrap();
            }
            let reply = wire.posted("/permission/access-check/reply").await;
            let key = if v2 && !matches!(version, "2.0.0" | "2.0.3") {
                "decision"
            } else {
                "reply"
            };
            assert_eq!(reply, json!({key:expected}), "{version}/{sandbox}/{auto}");
            assert_eq!(
                wire.input_count.load(std::sync::atomic::Ordering::SeqCst),
                count
            );
        }
    }
}

#[tokio::test]
async fn access_denies_a_dropped_resolver_and_a_failed_resume_policy_update() {
    for v2 in [false, true] {
        let mut wire = TurnWire::start_config(
            false,
            v2,
            false,
            None,
            "2.0.11",
            json!({"sandbox":"workspace-write","fixtureDroppedInput":true}),
            false,
        )
        .await;
        if v2 {
            wire.request("/api/model").await;
        }
        wire.request(if v2 { "/prompt" } else { "/prompt_async" })
            .await;
        let properties = json!({"id":"dropped","sessionID":"fixture","action":"edit"});
        if v2 {
            wire.v2("permission.asked", properties);
        } else {
            wire.bus
                .send(json!({"type":"permission.asked","properties":properties}))
                .unwrap();
        }
        let body = wire.posted("/permission/dropped/reply").await;
        assert_eq!(body, json!({if v2 {"decision"} else {"reply"}:"reject"}));
        drop(wire);
        let mut wire = TurnWire::start_config(
            false,
            v2,
            false,
            None,
            "2.0.11",
            json!({"resume":"fixture","sandbox":"workspace-write","plan":true,"fixtureRejectPermissions":true}),
            false,
        )
        .await;
        assert_eq!(wire.done().await.0, DoneStatus::Errored);
        assert!(
            !wire
                .posts
                .lock()
                .unwrap()
                .iter()
                .any(|(path, _)| path.ends_with("/prompt") || path.ends_with("/prompt_async"))
        );
        assert_eq!(
            wire.input_count.load(std::sync::atomic::Ordering::SeqCst),
            0
        );
    }
}

#[test]
fn saved_http_approval_metadata_keeps_inputs_and_drops_only_transport_identity() {
    let first = json!({"id":"one","sessionID":"session","action":"bash","resources":["cargo test"],"metadata":{"command":"cargo test"},"extra":{"cwd":"/project"}});
    let mut second = first.clone();
    second["id"] = json!("two");
    let a = access_approval_question(&first).approval.unwrap();
    let b = access_approval_question(&second).approval.unwrap();
    assert_eq!(a, b);
    assert_eq!(a.input["extra"]["cwd"], "/project");
    second["metadata"]["command"] = json!("different command");
    assert_ne!(
        a.input,
        access_approval_question(&second).approval.unwrap().input
    );
    assert!(
        access_approval_question(&json!({"id":"unknown","action":"bash"}))
            .approval
            .unwrap()
            .force_prompt
    );
}

#[test]
fn files_reach_opencode_with_the_answer_they_belong_to() {
    let asked = map_questions(&json!({"questions": [
        {"question": "Which layout?", "options": [{"label": "Grid"}]},
        {"question": "Which parts?", "options": [{"label": "Head"}], "multiple": true},
        {"question": "Go on?", "options": [{"label": "Yes"}], "custom": false}
    ]}));
    let questions: Vec<_> = asked.iter().map(|(_, question)| question.clone()).collect();
    let takes: Vec<_> = questions.iter().map(|q| q.takes_files).collect();
    assert_eq!(
        takes,
        [true, true, false],
        "no words of one's own, no files"
    );
    let given = |ix: usize, label: &str, files: &[&str]| UserInputAnswer {
        question_id: questions[ix].id.clone(),
        labels: vec![label.into()],
        attachments: files.iter().map(|&file| file.into()).collect(),
    };
    let answers = zuse_protocol::answer_files::for_agent(
        &questions,
        &[
            given(0, "Grid", &["/up/sketch.png"]),
            given(1, "Head", &["/up/notes.txt"]),
            given(2, "Yes", &[]),
        ],
    );
    let body = form_answer_body(&asked, &answers);
    let said: Vec<_> = body["answer"].as_object().unwrap().values().collect();
    let layout = said[0].as_str().unwrap();
    assert!(layout.starts_with("Grid\n") && layout.ends_with("- /up/sketch.png"));
    assert_eq!(said[1][0], "Head");
    assert!(said[1][1].as_str().unwrap().ends_with("- /up/notes.txt"));
    assert_eq!(said[2], "Yes");
}
