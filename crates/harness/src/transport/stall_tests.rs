//! SILENT-5: a model that stops responding is asked once more, then the turn
//! fails visibly. A fake model server plays each request's script.
use super::*;
use crate::{
    Message, ModelInput, RequestBudget, RequestPurpose, Role,
    broker::{AccountBroker, BrokerHost, Connection},
};
use serde_json::json;
use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

const BOUND: Duration = Duration::from_millis(300);

fn limits() -> Limits {
    Limits {
        reservation: Duration::from_secs(1),
        headers: BOUND,
        first_progress: BOUND,
        progress_idle: BOUND,
        reasoning: BOUND,
        silence: Duration::from_secs(1),
    }
}

/// What the fake model server does with one request.
#[derive(Clone)]
enum Reply {
    /// Reads the request and never answers.
    Hang,
    /// Answers 200, sends lifecycle events, then only keepalives.
    Keepalives,
    /// Sends visible text, then only keepalives.
    TextThenKeepalives,
    /// Sends each event after its delay, with keepalives in between.
    Events(Vec<(Duration, Value)>),
}

fn completed(text: &str) -> Vec<(Duration, Value)> {
    vec![
        (
            Duration::ZERO,
            json!({"type":"response.output_text.delta","delta":text}),
        ),
        (
            Duration::ZERO,
            json!({"type":"response.completed","response":{"status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":text}]}]}}),
        ),
    ]
}

struct Server {
    endpoint: String,
    requests: Arc<AtomicUsize>,
}

/// Request `n` gets `replies[n]`; later ones get the last reply.
async fn server(replies: Vec<Reply>) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/", listener.local_addr().unwrap());
    let requests = Arc::new(AtomicUsize::new(0));
    let count = requests.clone();
    tokio::spawn(async move {
        loop {
            let Ok((socket, _)) = listener.accept().await else {
                return;
            };
            let index = count.fetch_add(1, Ordering::SeqCst);
            let reply = replies[index.min(replies.len() - 1)].clone();
            tokio::spawn(answer(socket, reply));
        }
    });
    Server { endpoint, requests }
}

async fn answer(mut socket: TcpStream, reply: Reply) {
    let mut bytes = Vec::new();
    let mut chunk = [0; 4096];
    let boundary = loop {
        let Ok(n) = socket.read(&mut chunk).await else {
            return;
        };
        if n == 0 {
            return;
        }
        bytes.extend_from_slice(&chunk[..n]);
        if let Some(i) = bytes.windows(4).position(|p| p == b"\r\n\r\n") {
            break i + 4;
        }
    };
    let headers = String::from_utf8_lossy(&bytes[..boundary]).to_ascii_lowercase();
    let length = headers
        .lines()
        .find_map(|l| l.strip_prefix("content-length:"))
        .and_then(|s| s.trim().parse::<usize>().ok())
        .unwrap_or(0);
    while bytes.len() - boundary < length {
        match socket.read(&mut chunk).await {
            Ok(n) if n > 0 => bytes.extend_from_slice(&chunk[..n]),
            _ => return,
        }
    }
    if matches!(reply, Reply::Hang) {
        // Hold the connection open until the client gives up.
        let _ = socket.read(&mut chunk).await;
        return;
    }
    let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
    if socket.write_all(head.as_bytes()).await.is_err() {
        return;
    }
    let event = |value: &Value| format!("data: {value}\n\n");
    let mut send = Vec::new();
    match &reply {
        Reply::Keepalives => {
            send.push(event(
                &json!({"type":"response.created","response":{"id":"resp_stall"}}),
            ));
            send.push(event(&json!({"type":"response.in_progress"})));
        }
        Reply::TextThenKeepalives => {
            send.push(event(
                &json!({"type":"response.output_text.delta","delta":"partial"}),
            ));
        }
        Reply::Events(events) => {
            for (delay, value) in events {
                // Keepalives while waiting, as a proxy in front of a slow
                // model would send them.
                let mut waited = Duration::ZERO;
                while waited < *delay {
                    let step = Duration::from_millis(50).min(*delay - waited);
                    tokio::time::sleep(step).await;
                    waited += step;
                    if socket.write_all(b": ping\n\n").await.is_err() {
                        return;
                    }
                }
                if socket.write_all(event(value).as_bytes()).await.is_err() {
                    return;
                }
            }
            let _ = socket.shutdown().await;
            return;
        }
        Reply::Hang => unreachable!(),
    }
    for frame in send {
        if socket.write_all(frame.as_bytes()).await.is_err() {
            return;
        }
    }
    // Only keepalives from here on, for as long as the client listens.
    loop {
        tokio::time::sleep(Duration::from_millis(50)).await;
        if socket.write_all(b": ping\n\n").await.is_err() {
            return;
        }
    }
}

struct Budget(AtomicUsize);
#[async_trait]
impl RequestBudget for Budget {
    async fn reserve(&self) -> Result<(), Error> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

fn input(reasoning: Option<&str>, shown: Arc<std::sync::Mutex<String>>) -> ModelInput {
    ModelInput {
        root_id: "root".into(),
        agent_id: "root".into(),
        model: "fixture".into(),
        reasoning: reasoning.map(str::to_owned),
        messages: Arc::new(vec![
            Message::text(Role::System, "instructions"),
            Message::text(Role::User, "task"),
        ]),
        tools: Arc::new(crate::Tools::new()),
        purpose: RequestPurpose::Agent,
        retry_index: 0,
        cancel: CancellationToken::new(),
        text: Arc::new(move |delta| shown.lock().unwrap().push_str(&delta)),
        thinking: Arc::new(|_| {}),
        busy: Arc::new(|| {}),
        budget: Arc::new(Budget(AtomicUsize::new(0))),
        report: Arc::new(|_| {}),
    }
}

fn credential(endpoint: &str) -> Credential {
    Credential {
        connection_id: "account".into(),
        access_token: "fixture-token".into(),
        authorization_generation: 0,
        route: Route {
            endpoint: endpoint.into(),
            protocol: Protocol::Responses,
            subscription: false,
            authentication: Authentication::Bearer,
            betas: Vec::new(),
            capabilities: Capabilities {
                images: true,
                tools: true,
                reasoning: true,
                prompt_cache: false,
            },
            max_output_tokens: 4096,
            allowed_reasoning: None,
            tool_namespace: None,
            include_encrypted_reasoning: false,
            websocket: false,
            client_version: None,
        },
    }
}

/// The broker in front of the real transport, as a turn runs it.
struct Host {
    transport: NativeTransport,
    endpoint: String,
}
#[async_trait]
impl BrokerHost for Host {
    async fn connections(&self, _: &ModelInput) -> Result<Vec<Connection>, Error> {
        Ok(vec![Connection {
            id: "account".into(),
            authorized: true,
            preferred: true,
        }])
    }
    async fn request(&self, _: &str, input: ModelInput) -> Result<ModelOutput, Error> {
        self.transport
            .request(input, credential(&self.endpoint))
            .await
    }
    fn switched(&self, _: &str, _: Option<&str>, _: &str) {}
}

/// Runs one model request the way a turn does. Never longer than a few
/// seconds: the old transport waited forever on a keepalive-only stream.
async fn turn(server: &Server, reasoning: Option<&str>) -> (Result<ModelOutput, Error>, String) {
    turn_within(limits(), server, reasoning).await
}

async fn turn_within(
    limits: Limits,
    server: &Server,
    reasoning: Option<&str>,
) -> (Result<ModelOutput, Error>, String) {
    let shown = Arc::new(std::sync::Mutex::new(String::new()));
    let broker = AccountBroker::new(Arc::new(Host {
        transport: NativeTransport::new().unwrap().with_limits(limits),
        endpoint: server.endpoint.clone(),
    }));
    let result = tokio::time::timeout(
        Duration::from_secs(10),
        broker.request(input(reasoning, shown.clone())),
    )
    .await
    .expect("a stalled model must never leave the turn waiting");
    let shown = shown.lock().unwrap().clone();
    (result, shown)
}

fn code(result: &Result<ModelOutput, Error>) -> &str {
    match result {
        Err(Error::Model { code, .. }) => code,
        other => panic!("expected a model failure, got {:?}", other.as_ref().err()),
    }
}

#[tokio::test]
async fn a_keepalive_only_stream_stalls_and_is_asked_again() {
    let server = server(vec![Reply::Keepalives, Reply::Events(completed("hello"))]).await;
    let (result, shown) = turn(&server, None).await;
    assert_eq!(result.unwrap().text, "hello");
    assert_eq!(shown, "hello");
    assert_eq!(server.requests.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn keepalives_never_count_as_model_progress() {
    let server = server(vec![Reply::Keepalives]).await;
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        NativeTransport::new()
            .unwrap()
            .with_limits(limits())
            .request(
                input(None, Default::default()),
                credential(&server.endpoint),
            ),
    )
    .await
    .expect("keepalives must not keep a stalled stream alive");
    assert_eq!(code(&result), "model_stalled");
}

#[tokio::test]
async fn a_request_that_hangs_before_headers_is_asked_again_and_succeeds() {
    let server = server(vec![Reply::Hang, Reply::Events(completed("recovered"))]).await;
    let (result, _) = turn(&server, None).await;
    assert_eq!(result.unwrap().text, "recovered");
    assert_eq!(server.requests.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn two_stalls_end_the_request_with_a_visible_failure() {
    let server = server(vec![
        Reply::Keepalives,
        Reply::Hang,
        Reply::Events(completed("never")),
    ])
    .await;
    let (result, shown) = turn(&server, None).await;
    assert_eq!(code(&result), "model_headers_timeout");
    let message = result.unwrap_err().to_string();
    assert!(
        message.starts_with("The model stopped responding. Try again."),
        "{message}"
    );
    assert!(shown.is_empty());
    // Asked once more, never a third time.
    assert_eq!(server.requests.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_stall_after_visible_text_is_never_replayed() {
    let server = server(vec![
        Reply::TextThenKeepalives,
        Reply::Events(completed("again")),
    ])
    .await;
    let (result, shown) = turn(&server, None).await;
    assert_eq!(code(&result), "model_stalled");
    assert_eq!(shown, "partial");
    assert_eq!(server.requests.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn slow_reasoning_with_progress_never_times_out() {
    // The whole stream is longer than every bound and each gap a twentieth of
    // it, with keepalives in between: an event a busy machine delivers late
    // is still in time.
    let bound = Duration::from_secs(2);
    let limits = Limits {
        reservation: bound,
        headers: bound,
        first_progress: bound,
        progress_idle: bound,
        reasoning: bound,
        silence: bound,
    };
    let step = bound / 20;
    let mut events = (0..22)
        .map(|_| {
            (
                step,
                json!({"type":"response.reasoning_text.delta","delta":"thinking "}),
            )
        })
        .collect::<Vec<_>>();
    events.push((
        step,
        json!({"type":"response.output_item.added","output_index":0,"item":{"type":"message"}}),
    ));
    events.extend(completed("answer"));
    let server = server(vec![Reply::Events(events)]).await;
    for reasoning in [None, Some("high")] {
        let before = server.requests.load(Ordering::SeqCst);
        let (result, _) = turn_within(limits, &server, reasoning).await;
        assert_eq!(result.unwrap().text, "answer");
        assert_eq!(server.requests.load(Ordering::SeqCst), before + 1);
    }
}

#[test]
fn lifecycle_and_ping_events_are_not_progress() {
    for (protocol, event, expected) in [
        (
            Protocol::Responses,
            json!({"type":"response.created"}),
            false,
        ),
        (
            Protocol::Responses,
            json!({"type":"response.in_progress"}),
            false,
        ),
        (Protocol::Responses, json!({"type":"keepalive"}), false),
        (
            Protocol::Responses,
            json!({"type":"response.output_text.delta","delta":""}),
            false,
        ),
        (
            Protocol::Responses,
            json!({"type":"response.reasoning_summary_text.delta","delta":"x"}),
            true,
        ),
        (
            Protocol::Responses,
            json!({"type":"response.function_call_arguments.delta","delta":"{"}),
            true,
        ),
        (Protocol::Messages, json!({"type":"ping"}), false),
        (Protocol::Messages, json!({"type":"message_start"}), false),
        (
            Protocol::Messages,
            json!({"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"x"}}),
            true,
        ),
        (
            Protocol::ChatCompletions,
            json!({"choices":[{"delta":{"role":"assistant"}}]}),
            false,
        ),
        (
            Protocol::ChatCompletions,
            json!({"choices":[{"delta":{"reasoning_content":"x"}}]}),
            true,
        ),
        (
            Protocol::GenerateContent,
            json!({"usageMetadata":{}}),
            false,
        ),
    ] {
        assert_eq!(stream::progress(protocol, &event), expected, "{event}");
    }
}
