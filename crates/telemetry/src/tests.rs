//! The whole way: agent events in, what a collector receives out.
use crate::{Exporter, Started, Usage};
use opentelemetry_proto::tonic::{
    collector::{metrics::v1::ExportMetricsServiceRequest, trace::v1::ExportTraceServiceRequest},
    common::v1::{KeyValue, any_value::Value},
    metrics::v1::{Metric, metric::Data, number_data_point},
    trace::v1::Span,
};
use prost::Message;
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use zuse_protocol::{
    AgentEvent, DoneStatus, HarnessId, ToolCall,
    telemetry::{Change, Problem, Sending},
    usage::TokenCounts,
};

const SECRET: &str = "s3cret-from-the-chat";

/// A collector that keeps what it gets and answers with one status.
struct Collector {
    address: String,
    requests: Arc<Mutex<Vec<Received>>>,
}

struct Received {
    path: String,
    head: String,
    body: Vec<u8>,
}

impl Collector {
    async fn start(status: u16) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let requests: Arc<Mutex<Vec<Received>>> = Arc::default();
        let kept = requests.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let kept = kept.clone();
                tokio::spawn(async move {
                    receive(stream, status, &kept).await;
                });
            }
        });
        Self { address, requests }
    }

    /// One that takes connections and never answers.
    async fn stuck() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let mut open = Vec::new();
            while let Ok((stream, _)) = listener.accept().await {
                open.push(stream);
            }
        });
        address
    }

    fn bodies<T: Message + Default>(&self, path: &str) -> Vec<T> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|request| request.path == path)
            .map(|request| T::decode(request.body.as_slice()).unwrap())
            .collect()
    }

    fn spans(&self) -> Vec<Span> {
        self.bodies::<ExportTraceServiceRequest>("/v1/traces")
            .into_iter()
            .flat_map(|request| request.resource_spans)
            .flat_map(|resource| resource.scope_spans)
            .flat_map(|scope| scope.spans)
            .collect()
    }

    fn metrics(&self) -> Vec<Metric> {
        self.bodies::<ExportMetricsServiceRequest>("/v1/metrics")
            .into_iter()
            .flat_map(|request| request.resource_metrics)
            .flat_map(|resource| resource.scope_metrics)
            .flat_map(|scope| scope.metrics)
            .collect()
    }
}

/// Keeps the request before it answers: a test looks as soon as it has the
/// answer.
async fn receive(mut stream: TcpStream, status: u16, kept: &Mutex<Vec<Received>>) -> Option<()> {
    let mut bytes = Vec::new();
    let split = loop {
        if let Some(at) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
            break at;
        }
        if stream.read_buf(&mut bytes).await.ok()? == 0 {
            return None;
        }
    };
    let head = String::from_utf8(bytes[..split].to_vec()).unwrap();
    let length: usize = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse().unwrap())
        })
        .unwrap_or(0);
    let mut body = bytes[split + 4..].to_vec();
    while body.len() < length {
        stream.read_buf(&mut body).await.ok()?;
    }
    kept.lock().unwrap().push(Received {
        path: head.split(' ').nth(1).unwrap().to_owned(),
        head,
        body,
    });
    stream
        .write_all(
            format!("HTTP/1.1 {status} Status\r\ncontent-length: 0\r\nconnection: close\r\n\r\n")
                .as_bytes(),
        )
        .await
        .ok()
}

fn exporter(folder: &tempfile::TempDir, address: &str) -> Exporter {
    let exporter = Exporter::with_variables(folder.path(), "1.2.3", |_| None);
    exporter.change(change(address, None)).unwrap();
    exporter
}

fn change(address: &str, headers: Option<&str>) -> Change {
    Change {
        enabled: true,
        endpoint: address.into(),
        headers: headers.map(str::to_owned),
    }
}

fn started(chat: &str) -> Started<'_> {
    Started {
        chat,
        harness: HarnessId::ClaudeCode,
        model: Some("model-one"),
        queued: Some(Duration::from_millis(1500)),
        nested: false,
    }
}

fn call(id: &str, call: ToolCall) -> AgentEvent {
    AgentEvent::ToolCall {
        id: id.into(),
        call,
    }
}

fn result(id: &str, is_error: bool) -> AgentEvent {
    AgentEvent::ToolResult {
        id: id.into(),
        is_error,
        output: Some(SECRET.into()),
        diff: None,
    }
}

fn below(parent: &str, event: AgentEvent) -> AgentEvent {
    AgentEvent::Subagent {
        parent_tool_use_id: parent.into(),
        event: Box::new(event),
    }
}

fn text<'a>(attributes: &'a [KeyValue], name: &str) -> Option<&'a str> {
    match value(attributes, name)? {
        Value::StringValue(text) => Some(text),
        _ => None,
    }
}

fn number(attributes: &[KeyValue], name: &str) -> f64 {
    match value(attributes, name) {
        Some(Value::DoubleValue(number)) => *number,
        Some(Value::IntValue(number)) => *number as f64,
        other => panic!("{name}: {other:?}"),
    }
}

fn value<'a>(attributes: &'a [KeyValue], name: &str) -> Option<&'a Value> {
    attributes
        .iter()
        .find(|attribute| attribute.key == name)?
        .value
        .as_ref()?
        .value
        .as_ref()
}

/// A turn that says its secret everywhere an agent can say something.
fn talkative_turn(exporter: &Exporter) {
    let mut turn = exporter.turn(started("chat-1"));
    for event in [
        AgentEvent::TextDelta {
            text: SECRET.into(),
        },
        call(
            "read",
            ToolCall::ReadFile {
                path: format!("/home/me/{SECRET}.md"),
            },
        ),
        result("read", false),
        call(
            "spawn",
            ToolCall::Unknown {
                name: format!("Agent: {SECRET}"),
                input: None,
            },
        ),
        below(
            "spawn",
            call(
                "test",
                ToolCall::Exec {
                    command: format!("test {SECRET}"),
                },
            ),
        ),
        below("spawn", result("test", true)),
        result("spawn", false),
        call(
            "mcp",
            ToolCall::Mcp {
                server: SECRET.into(),
                tool: "create_issue".into(),
                input: None,
            },
        ),
        result("mcp", false),
        // A title in place of a name.
        call(
            "title",
            ToolCall::Unknown {
                name: format!("Read {SECRET}.md"),
                input: None,
            },
        ),
    ] {
        turn.observe(&event);
    }
    turn.finish(
        DoneStatus::Errored,
        Some(&format!("429 rate limit exceeded for {SECRET}")),
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_arrives_as_one_trace_without_what_was_said() {
    let collector = Collector::start(200).await;
    let folder = tempfile::tempdir().unwrap();
    let exporter = exporter(&folder, &collector.address);
    talkative_turn(&exporter);
    exporter.close(Duration::from_secs(10)).await;

    let spans = collector.spans();
    let named = |name: &str| {
        spans
            .iter()
            .find(|span| span.name == name)
            .unwrap_or_else(|| panic!("no {name}"))
    };
    let turn = named("invoke_agent claude-code");
    let agent = named("execute_tool agent");
    let shell = named("execute_tool shell");
    assert_eq!(spans.len(), 6);
    assert!(spans.iter().all(|span| span.trace_id == turn.trace_id));
    assert!(turn.parent_span_id.is_empty());
    for tool in ["read_file", "agent", "create_issue", "other"] {
        let tool = named(&format!("execute_tool {tool}"));
        assert_eq!(tool.parent_span_id, turn.span_id);
    }
    assert_eq!(shell.parent_span_id, agent.span_id);
    assert_eq!(text(&shell.attributes, "error.type"), Some("tool_error"));
    assert_eq!(text(&agent.attributes, "error.type"), None);

    assert_eq!(
        text(&turn.attributes, "gen_ai.request.model"),
        Some("model-one")
    );
    assert_eq!(
        text(&turn.attributes, "gen_ai.conversation.id"),
        Some("chat-1")
    );
    assert_eq!(number(&turn.attributes, "zuse.turn.queue.duration"), 1.5);
    assert_eq!(
        text(&turn.attributes, "error.type"),
        Some(zuse_protocol::failure_class::FailureClass::ModelCapacity.as_str())
    );

    for request in collector.requests.lock().unwrap().iter() {
        let sent = String::from_utf8_lossy(&request.body);
        assert!(!sent.contains(SECRET), "{} holds the secret", request.path);
        assert!(!sent.contains("/home/"), "{} holds a path", request.path);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn waiting_for_a_tool_or_an_answer_is_not_model_time() {
    let collector = Collector::start(200).await;
    let folder = tempfile::tempdir().unwrap();
    let exporter = exporter(&folder, &collector.address);
    let mut turn = exporter.turn(started("chat-1"));
    let pause = Duration::from_millis(300);
    turn.observe(&call(
        "one",
        ToolCall::Exec {
            command: "true".into(),
        },
    ));
    turn.observe(&AgentEvent::InputRequested {
        request_id: "ask".into(),
        questions: Vec::new(),
    });
    tokio::time::sleep(pause).await;
    turn.observe(&result("one", false));
    tokio::time::sleep(pause).await;
    turn.observe(&AgentEvent::InputResolved {
        request_id: "ask".into(),
        answers: Vec::new(),
    });
    turn.finish(DoneStatus::Completed, None);
    exporter.close(Duration::from_secs(10)).await;

    let spans = collector.spans();
    let turn = spans.iter().find(|span| span.parent_span_id.is_empty());
    let turn = turn.unwrap();
    let took = (turn.end_time_unix_nano - turn.start_time_unix_nano) as f64 / 1e9;
    let model = number(&turn.attributes, "zuse.turn.model.duration");
    assert!(took >= 0.6, "{took}");
    assert!(model < took - 0.59, "{model} of {took}");
}

fn totals(metrics: &[Metric], name: &str) -> f64 {
    let metric = metrics.iter().rfind(|metric| metric.name == name);
    match metric.and_then(|metric| metric.data.as_ref()) {
        Some(Data::Sum(sum)) => sum
            .data_points
            .iter()
            .map(|point| match point.value.unwrap() {
                number_data_point::Value::AsInt(number) => number as f64,
                number_data_point::Value::AsDouble(number) => number,
            })
            .sum(),
        Some(Data::Histogram(histogram)) => histogram
            .data_points
            .iter()
            .map(|point| point.count as f64)
            .sum(),
        other => panic!("{name}: {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn tokens_and_cost_are_counted_once() {
    let collector = Collector::start(200).await;
    let folder = tempfile::tempdir().unwrap();
    let exporter = exporter(&folder, &collector.address);
    let mut tokens = TokenCounts {
        input_tokens: 100,
        output_tokens: 20,
        cache_read_tokens: 1000,
        cache_creation_tokens: 50,
        reasoning_tokens: 5,
    };
    let look = |tokens: &TokenCounts, cost: f64| {
        exporter.usage(std::iter::once(Usage {
            id: "one",
            harness: HarnessId::ClaudeCode,
            model: "model-one",
            tokens,
            cost_usd: Some(cost),
        }));
    };
    look(&tokens, 0.25);
    look(&tokens, 0.25);
    // The same record, further on.
    tokens.output_tokens = 60;
    look(&tokens, 0.75);
    exporter.close(Duration::from_secs(10)).await;

    let metrics = collector.metrics();
    let usage = "gen_ai.client.inference.usage";
    assert_eq!(totals(&metrics, &format!("{usage}.input_tokens")), 1150.);
    assert_eq!(totals(&metrics, &format!("{usage}.output_tokens")), 60.);
    assert_eq!(
        totals(&metrics, &format!("{usage}.cache_read.input_tokens")),
        1000.
    );
    assert_eq!(totals(&metrics, "zuse.usage.cost"), 0.75);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_is_measured_without_naming_its_chat() {
    let collector = Collector::start(200).await;
    let folder = tempfile::tempdir().unwrap();
    let exporter = exporter(&folder, &collector.address);
    talkative_turn(&exporter);
    exporter.close(Duration::from_secs(10)).await;

    let metrics = collector.metrics();
    for (name, count) in [
        ("gen_ai.invoke_agent.duration", 1.),
        ("gen_ai.invoke_agent.tool_calls", 1.),
        // The one that the turn's end cut off has no duration.
        ("gen_ai.execute_tool.duration", 4.),
        ("zuse.turn.model.duration", 1.),
        ("zuse.turn.queue.duration", 1.),
    ] {
        assert_eq!(totals(&metrics, name), count, "{name}");
    }
    assert!(!format!("{metrics:?}").contains("chat-1"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stuck_collector_costs_an_agent_nothing() {
    let folder = tempfile::tempdir().unwrap();
    let exporter = exporter(&folder, &Collector::stuck().await);
    let began = Instant::now();
    // Far more spans than the queue holds.
    for _ in 0..200 {
        let mut turn = exporter.turn(started("chat-1"));
        for tool in 0..100 {
            let id = tool.to_string();
            turn.observe(&call(
                &id,
                ToolCall::Exec {
                    command: "true".into(),
                },
            ));
            turn.observe(&result(&id, false));
        }
        turn.finish(DoneStatus::Completed, None);
    }
    assert!(began.elapsed() < Duration::from_secs(5));
    // Quitting doesn't wait for it either.
    let closing = Instant::now();
    exporter.close(Duration::from_millis(200)).await;
    assert!(closing.elapsed() < Duration::from_secs(2));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_collector_shows_in_the_settings() {
    let folder = tempfile::tempdir().unwrap();
    let exporter = exporter(&folder, &nobody().await);
    assert_eq!(exporter.settings().sending, Sending::Ready);
    talkative_turn(&exporter);
    let export = exporter.export().unwrap();
    exporter.close(Duration::from_secs(20)).await;
    assert_eq!(
        export.health.sending(),
        Sending::Failing {
            problem: Problem::Unreachable
        }
    );
}

async fn nobody() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    format!("http://{}", listener.local_addr().unwrap())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_test_says_whether_the_collector_takes_data() {
    let folder = tempfile::tempdir().unwrap();
    let exporter = Exporter::with_variables(folder.path(), "1.2.3", |_| None);
    let test = async |address: &str| exporter.test(change(address, Some("x-key=abc"))).await;

    let collector = Collector::start(200).await;
    assert_eq!(test(&collector.address).await, Ok(()));
    let requests = std::mem::take(&mut *collector.requests.lock().unwrap());
    assert_eq!(requests.len(), 2);
    for request in requests {
        assert!(request.head.contains("x-key: abc"), "{}", request.head);
        assert!(request.body.is_empty());
    }

    let strict = Collector::start(401).await;
    assert_eq!(
        test(&strict.address).await,
        Err(Problem::Refused { status: 401 })
    );
    assert_eq!(test(&nobody().await).await, Err(Problem::Unreachable));
    assert_eq!(test("collector").await, Err(Problem::Address));
    // Trying is not saving.
    assert_eq!(exporter.settings(), Default::default());
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_survive_and_keep_the_key_to_themselves() {
    let folder = tempfile::tempdir().unwrap();
    let address = nobody().await;
    let first = Exporter::with_variables(folder.path(), "1.2.3", |_| None);
    assert_eq!(first.settings(), Default::default());
    let shown = first.change(change(&address, Some("x-key=abc"))).unwrap();
    assert!(shown.has_headers);
    assert!(!serde_json::to_string(&shown).unwrap().contains("abc"));

    let again = Exporter::with_variables(folder.path(), "1.2.3", |_| None);
    assert_eq!(again.settings(), shown);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let file = std::fs::metadata(folder.path().join("telemetry.json")).unwrap();
        assert_eq!(file.permissions().mode() & 0o077, 0);
    }
    // Saving again keeps the key, and another address doesn't get it.
    assert!(again.change(change(&address, None)).unwrap().has_headers);
    let moved = again.change(change("http://127.0.0.1:9", None)).unwrap();
    assert!(!moved.has_headers);

    let off = again.change(Change::default()).unwrap();
    assert_eq!(off.sending, Sending::Off);
    assert!(again.export().is_none());
}
