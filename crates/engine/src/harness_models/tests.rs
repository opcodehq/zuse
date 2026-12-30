use super::*;
use axum::{Json, Router, http::HeaderMap, routing::get};
use serde_json::json;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use zuse_harness::{RequestBudget, Tools, Usage};
use zuse_model_accounts::ConnectionState;
struct Source {
    rows: Mutex<Vec<Connection>>,
    mismatch: AtomicBool,
    lifetime: CancellationToken,
}
#[async_trait]
impl Accounts for Source {
    fn lifetime(&self, _: &str) -> CancellationToken {
        self.lifetime.clone()
    }
    async fn list(&self) -> Result<Vec<Connection>, Error> {
        Ok(lock(&self.rows).clone())
    }
    async fn credential(&self, id: &str) -> Result<Credential, Error> {
        let rows = lock(&self.rows);
        let row = rows
            .iter()
            .find(|row| row.id == id && row.authorized)
            .ok_or(Error::AccountsUnavailable)?;
        Ok(Credential {
            connection_id: id.into(),
            provider: if self.mismatch.load(Ordering::Acquire) {
                Provider::Supergrok
            } else {
                row.provider
            },
            access_token: format!("token-{id}"),
        })
    }
}
#[derive(Default)]
struct MockWire {
    calls: Mutex<Vec<(String, String)>>,
    fail_a: AtomicU8,
    closed: AtomicBool,
    slow: AtomicBool,
    started: tokio::sync::Notify,
    active: AtomicUsize,
}
#[async_trait]
impl Wire for MockWire {
    async fn request(
        &self,
        input: ModelInput,
        credential: AccountCredential,
    ) -> Result<ModelOutput, Error> {
        struct Active<'a>(&'a AtomicUsize);
        impl Drop for Active<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }
        self.active.fetch_add(1, Ordering::SeqCst);
        let _active = Active(&self.active);
        assert_eq!(
            credential.access_token,
            format!("token-{}", credential.connection_id)
        );
        assert!(!input.model.contains('/'));
        assert!(matches!(
            credential.provider.as_str(),
            "chatgpt" | "supergrok" | "local"
        ));
        lock(&self.calls).push((credential.connection_id.clone(), input.model));
        if self.slow.load(Ordering::Acquire) {
            self.started.notify_one();
            std::future::pending::<()>().await;
        }
        if credential.connection_id == "a" {
            match self.fail_a.load(Ordering::Acquire) {
                1 => {
                    return Err(failure(
                        "subscription_sharing_usage_limit_exceeded",
                        Some(429),
                    ));
                }
                2 => return Err(failure("http_401", Some(401))),
                _ => {}
            }
        }
        Ok(ModelOutput {
            messages: vec![],
            calls: vec![],
            text: credential.connection_id.clone(),
            usage: Usage {
                connection_id: credential.connection_id,
                ..Default::default()
            },
        })
    }
    async fn close(&self) {
        self.closed.store(true, Ordering::Release);
    }
}
#[derive(Default)]
struct Budget(AtomicUsize);
#[async_trait]
impl RequestBudget for Budget {
    async fn reserve(&self) -> Result<(), Error> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}
fn input(root: &str, agent: &str, model: &str, budget: Arc<Budget>) -> ModelInput {
    ModelInput {
        root_id: root.into(),
        agent_id: agent.into(),
        model: model.into(),
        reasoning: None,
        messages: Arc::new(vec![]),
        tools: Arc::new(Tools::new()),
        purpose: Default::default(),
        retry_index: 0,
        cancel: CancellationToken::new(),
        text: Arc::new(|_| {}),
        thinking: Arc::new(|_| {}),
        busy: Arc::new(|| {}),
        budget,
        report: Arc::new(|_| {}),
    }
}
fn row(id: &str, provider: Provider, preferred: bool) -> Connection {
    Connection {
        provider,
        storage: "local".into(),
        id: id.into(),
        client_id: "fixture-client".into(),
        name: if id == "a" {
            "personal@example.test".into()
        } else {
            id.into()
        },
        email: None,
        created_at: 1,
        preferred,
        authorized: true,
        status: ConnectionState::Connected,
        plan_notice_seen: true,
        authorization_generation: 1,
    }
}
struct Fixture {
    models: HarnessModels,
    source: Arc<Source>,
    wire: Arc<MockWire>,
    http_calls: Arc<AtomicUsize>,
    gate: Arc<AtomicBool>,
    /// Every ChatGPT list read fails while set.
    down: Arc<AtomicBool>,
    started: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
    server: tokio::task::JoinHandle<()>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.models.transport.stop.cancel();
        self.server.abort();
    }
}
impl Fixture {
    async fn new() -> Self {
        let source = Arc::new(Source {
            rows: Mutex::new(vec![
                row("a", Provider::Chatgpt, true),
                row("b", Provider::Chatgpt, false),
                row("g", Provider::Supergrok, true),
            ]),
            mismatch: AtomicBool::new(false),
            lifetime: CancellationToken::new(),
        });
        let wire = Arc::new(MockWire::default());
        let http_calls = Arc::new(AtomicUsize::new(0));
        let calls = http_calls.clone();
        let gate = Arc::new(AtomicBool::new(false));
        let started = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let gated = gate.clone();
        let down = Arc::new(AtomicBool::new(false));
        let failing = down.clone();
        let entered = started.clone();
        let resume = release.clone();
        let router=Router::new().route("/openai",get(move |headers:HeaderMap|{
            let calls=calls.clone();let down=failing.clone();let gate=gated.clone();let started=entered.clone();let release=resume.clone();
            async move {
                let token=headers.get("authorization").unwrap().to_str().unwrap();assert!(matches!(token,"Bearer token-a"|"Bearer token-b"|"Bearer token-limited"));
                calls.fetch_add(1,Ordering::SeqCst);started.notify_one();if gate.load(Ordering::Acquire){release.notified().await;}
                if down.load(Ordering::Acquire) {return Err(axum::http::StatusCode::SERVICE_UNAVAILABLE);}
                let mut rows=vec![json!({"slug":"beta","visibility":"list"}),json!({"slug":"hidden","visibility":"hide"}),json!({"slug":"bad/id","visibility":"list"})];
                if token!="Bearer token-limited" {rows.push(json!({"slug":"alpha","display_name":"Alpha","visibility":"list","context_window":32000,"auto_compact_token_limit":24000,"effective_context_window_percent":95.5}));}
                Ok(Json(json!({"models":rows})))
            }
        })).route("/xai",get({let calls=http_calls.clone();move |headers:HeaderMap|{let calls=calls.clone();async move {
            assert_eq!(headers.get("authorization").unwrap(),"Bearer token-g");calls.fetch_add(1,Ordering::SeqCst);
            Json(json!({"data":[{"id":"gamma","max_context_window":64000},{"id":"image-fixture"},{"id":"voice-fixture"}]}))
        }}}));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        let models = HarnessModels::configured(
            source.clone(),
            wire.clone(),
            [
                format!("http://{address}/openai"),
                format!("http://{address}/xai"),
            ],
        )
        .unwrap();
        Self {
            models,
            source,
            wire,
            http_calls,
            gate,
            down,
            started,
            release,
            server,
        }
    }
}
#[tokio::test]
async fn a_provider_mismatch_cannot_send_credentials_to_another_model_endpoint() {
    let fixture = Fixture::new().await;
    fixture.source.mismatch.store(true, Ordering::Release);
    let connection = lock(&fixture.source.rows)[0].clone();
    assert!(fixture.models.transport.models(&connection).await.is_err());
    assert!(
        fixture
            .models
            .transport
            .request(
                "a",
                input("root", "root", "chatgpt/alpha", Arc::new(Budget::default()))
            )
            .await
            .is_err()
    );
    assert_eq!(fixture.http_calls.load(Ordering::SeqCst), 0);
    assert!(lock(&fixture.wire.calls).is_empty());
}
#[tokio::test]
async fn identity_retirement_cancels_an_active_model_stream() {
    let fixture = Fixture::new().await;
    fixture.wire.slow.store(true, Ordering::Release);
    let models = fixture.models.clone();
    let pending = tokio::spawn(async move {
        models
            .request(input(
                "root",
                "root",
                "chatgpt/alpha",
                Arc::new(Budget::default()),
            ))
            .await
    });
    tokio::time::timeout(Duration::from_secs(3), fixture.wire.started.notified())
        .await
        .unwrap();
    fixture.source.lifetime.cancel();
    assert!(matches!(pending.await.unwrap(), Err(Error::Interrupted)));
    assert_eq!(fixture.wire.active.load(Ordering::SeqCst), 0);
}
#[tokio::test]
async fn unqualified_and_unentitled_models_never_reach_the_sdk() {
    let fixture = Fixture::new().await;
    let budget = Arc::new(Budget::default());
    for model in [
        "alpha",
        "other/alpha",
        "chatgpt/alpha/extra",
        "chatgpt/has space",
    ] {
        assert!(
            fixture
                .models
                .request(input("root", "root", model, budget.clone()))
                .await
                .is_err()
        );
    }
    assert_eq!(fixture.http_calls.load(Ordering::SeqCst), 0);
    assert!(matches!(
        fixture
            .models
            .request(input("root", "root", "chatgpt/not-entitled", budget))
            .await,
        Err(Error::AccountsUnavailable)
    ));
    assert!(lock(&fixture.wire.calls).is_empty());
}
#[tokio::test]
async fn managed_wire_forwards_tools_and_retries_only_transport_failures() {
    use axum::routing::post;
    use zuse_harness::{ToolCategory, ToolDefinition};
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let router = Router::new()
        .route("/v1/inference/models",get(|| async {Json(json!({"data":[{"id":"fixture/model","label":"Fixture","contextWindowTokens":100000,"maxOutputTokens":100,"reasoning":[],"inputMicrosPerMillion":1000000,"outputMicrosPerMillion":2000000}]}))}))
        .route("/v1/inference/responses",post(move |headers:HeaderMap,Json(body):Json<Value>| {
            let count=count.clone(); async move {
                assert!(headers.contains_key("x-zuse-request-id"));
                assert_eq!(headers["authorization"], "Bearer zuse-inference.fixture");
                assert_eq!(headers["x-zuse-chat-id"],"managed-root");
                assert_eq!(body["model"],"fixture/model");
                assert_eq!(body["tools"][0]["name"],"read_file");
                assert_eq!(body["tools"][0]["parameters"]["required"],json!(["path"]));
                let attempt=count.fetch_add(1,Ordering::SeqCst);
                if attempt == 1 { return (axum::http::StatusCode::SERVICE_UNAVAILABLE,[("content-type","text/event-stream")],String::new()); }
                if attempt == 2 { return (axum::http::StatusCode::UNAUTHORIZED,[("content-type","text/event-stream")],String::new()); }
                let event=json!({"type":"response.completed","response":{"status":"completed","output":[{"type":"function_call","id":"fc_1","call_id":"call_1","name":"read_file","arguments":"{\"path\":\"README.md\"}"}],"usage":{"input_tokens":10,"output_tokens":5}}});
                (axum::http::StatusCode::OK,[("content-type","text/event-stream")],format!("data: {event}\n\n"))
            }
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let source = Arc::new(Source {
        rows: Mutex::new(vec![]),
        mismatch: AtomicBool::new(false),
        lifetime: CancellationToken::new(),
    });
    let models = HarnessModels::configured(
        source,
        Arc::new(NativeTransport::new().unwrap()),
        [String::new(), String::new()],
    )
    .unwrap();
    models
        .set_hosted_managed_inference(
            "computer".into(),
            origin,
            Arc::new(crate::harness_managed::FixtureGrant),
            CancellationToken::new(),
        )
        .unwrap();
    let mut request = input(
        "managed-root",
        "managed-root",
        "managed/fixture/model",
        Arc::new(Budget::default()),
    );
    request.tools = Arc::new(Tools::from([(
        "read_file".into(),
        ToolDefinition {
            description: "Read a file".into(),
            parameters: json!({"type":"object","properties":{"path":{"type":"string"}},"required":["path"],"additionalProperties":false}),
            category: ToolCategory::Read,
        },
    )]));
    let output = models.request(request.clone()).await.unwrap();
    assert_eq!(output.calls.len(), 1);
    assert_eq!(output.calls[0].name, "read_file");
    // A 503 before any output is retried; the 401 that answers the retry is
    // a refusal and is not.
    assert!(models.request(request.clone()).await.is_err());
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert!(models.request(request).await.is_ok());
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    models.shutdown().await;
    server.abort();
}
/// Credit models served by `responses`, the fixture of the server's
/// `/v1/inference/responses` route.
async fn managed_models(
    responses: axum::routing::MethodRouter,
) -> (HarnessModels, tokio::task::JoinHandle<()>) {
    managed_models_on(responses, NativeTransport::new().unwrap()).await
}
async fn managed_models_on(
    responses: axum::routing::MethodRouter,
    transport: NativeTransport,
) -> (HarnessModels, tokio::task::JoinHandle<()>) {
    let router = Router::new()
        .route("/v1/inference/models",get(|| async {Json(json!({"data":[{"id":"fixture/model","label":"Fixture","contextWindowTokens":100000,"maxOutputTokens":100,"reasoning":[],"inputMicrosPerMillion":1000000,"outputMicrosPerMillion":2000000}]}))}))
        .route("/v1/inference/responses", responses);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let source = Arc::new(Source {
        rows: Mutex::new(vec![]),
        mismatch: AtomicBool::new(false),
        lifetime: CancellationToken::new(),
    });
    let models =
        HarnessModels::configured(source, Arc::new(transport), [String::new(), String::new()])
            .unwrap();
    models
        .set_hosted_managed_inference(
            "computer".into(),
            origin,
            Arc::new(crate::harness_managed::FixtureGrant),
            CancellationToken::new(),
        )
        .unwrap();
    (models, server)
}
/// An SSE reply carrying `events`, then cut like a dropped gateway socket
/// (the computer's relay ends the body with an error).
fn cut_stream(events: Vec<Value>) -> axum::response::Response {
    use axum::response::IntoResponse;
    use futures::StreamExt;
    let events = futures::stream::iter(
        events
            .into_iter()
            .map(|event| Ok::<_, std::io::Error>(format!("data: {event}\n\n"))),
    );
    // The cut comes after what was sent has reached the computer.
    let cut = futures::stream::once(async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        Err(std::io::Error::other("inference_relay_disconnected"))
    });
    (
        axum::http::StatusCode::OK,
        [("content-type", "text/event-stream")],
        axum::body::Body::from_stream(events.chain(cut)),
    )
        .into_response()
}
fn completed_stream(text: &str) -> axum::response::Response {
    use axum::response::IntoResponse;
    let delta = json!({"type":"response.output_text.delta","delta":text});
    let done = json!({"type":"response.completed","response":{"status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":text}]}],"usage":{"input_tokens":10,"output_tokens":5}}});
    (
        axum::http::StatusCode::OK,
        [("content-type", "text/event-stream")],
        format!("data: {delta}\n\ndata: {done}\n\n"),
    )
        .into_response()
}
/// SILENT-5: an SSE reply that opens like a real one, then carries only
/// keepalive comments for as long as the computer listens.
fn keepalive_stream() -> axum::response::Response {
    use axum::response::IntoResponse;
    use futures::StreamExt;
    let created = json!({"type":"response.created","response":{"id":"resp_stall"}});
    let opening = futures::stream::iter([
        Ok::<_, std::io::Error>(format!("data: {created}\n\n")),
        Ok(format!(
            "data: {}\n\n",
            json!({"type":"response.in_progress"})
        )),
    ]);
    let pings = futures::stream::unfold((), |()| async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        Some((Ok(": ping\n\n".to_owned()), ()))
    });
    (
        axum::http::StatusCode::OK,
        [("content-type", "text/event-stream")],
        axum::body::Body::from_stream(opening.chain(pings)),
    )
        .into_response()
}
fn stall_limits() -> zuse_harness::transport::Limits {
    let bound = Duration::from_millis(300);
    zuse_harness::transport::Limits {
        reservation: Duration::from_secs(1),
        headers: bound,
        first_progress: bound,
        progress_idle: bound,
        reasoning: bound,
        silence: Duration::from_secs(1),
    }
}
// SILENT-5 (staging gate 51059637385, flow 11): a new Intern's kickoff on a
// credit model waited seven minutes on a stream that carried no model
// events. The stall is asked once more, and the second answer shows.
#[tokio::test]
async fn a_managed_stream_of_keepalives_stalls_and_is_asked_again() {
    use axum::routing::post;
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let (models, server) = managed_models_on(
        post(move || {
            let attempt = count.fetch_add(1, Ordering::SeqCst);
            async move {
                if attempt == 0 {
                    keepalive_stream()
                } else {
                    completed_stream("hello")
                }
            }
        }),
        NativeTransport::new().unwrap().with_limits(stall_limits()),
    )
    .await;
    let shown = Arc::new(Mutex::new(String::new()));
    let mut request = input(
        "managed-root",
        "managed-root",
        "managed/fixture/model",
        Arc::new(Budget::default()),
    );
    let sink = shown.clone();
    request.text = Arc::new(move |delta| lock(&sink).push_str(&delta));
    tokio::time::timeout(Duration::from_secs(10), models.request(request))
        .await
        .expect("keepalives must not hold the turn")
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(*lock(&shown), "hello");
    models.shutdown().await;
    server.abort();
}
/// SILENT-5: a model that stalls twice ends the turn with words the app
/// shows ("The model stopped responding"), never silence.
#[tokio::test]
async fn a_managed_model_that_stalls_twice_fails_visibly() {
    use axum::routing::post;
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let (models, server) = managed_models_on(
        post(move || {
            count.fetch_add(1, Ordering::SeqCst);
            async move { keepalive_stream() }
        }),
        NativeTransport::new().unwrap().with_limits(stall_limits()),
    )
    .await;
    let result = tokio::time::timeout(
        Duration::from_secs(10),
        models.request(input(
            "managed-root",
            "managed-root",
            "managed/fixture/model",
            Arc::new(Budget::default()),
        )),
    )
    .await
    .expect("a stalled model must end the turn");
    let error = result.unwrap_err();
    assert!(
        matches!(&error, Error::Model { code, .. } if code == "managed_inference_model_stalled"),
        "{error:?}"
    );
    assert!(
        error
            .to_string()
            .starts_with("The model stopped responding. Try again."),
        "{error}"
    );
    assert_eq!(
        zuse_protocol::failure_class::FailureClass::classify(&error.to_string()),
        zuse_protocol::failure_class::FailureClass::Stalled
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    models.shutdown().await;
    server.abort();
}
// INF-13: the 2026-12-21 first turn on a new computer lost its stream when
// the gateway socket dropped before the model said anything.
#[tokio::test]
async fn a_managed_stream_cut_before_any_output_is_retried_and_succeeds() {
    use axum::routing::post;
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let (models, server) = managed_models(post(move || {
        let attempt = count.fetch_add(1, Ordering::SeqCst);
        async move {
            if attempt == 0 {
                cut_stream(vec![
                    json!({"type":"response.created","response":{"id":"resp_1"}}),
                ])
            } else {
                completed_stream("hello")
            }
        }
    }))
    .await;
    let shown = Arc::new(Mutex::new(String::new()));
    let mut request = input(
        "managed-root",
        "managed-root",
        "managed/fixture/model",
        Arc::new(Budget::default()),
    );
    let sink = shown.clone();
    request.text = Arc::new(move |delta| lock(&sink).push_str(&delta));
    models.request(request).await.unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(*lock(&shown), "hello");
    models.shutdown().await;
    server.abort();
}
// INF-14: a retry after visible output would append a second answer.
#[tokio::test]
async fn a_managed_stream_cut_after_output_is_not_retried() {
    use axum::routing::post;
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let (models, server) = managed_models(post(move || {
        count.fetch_add(1, Ordering::SeqCst);
        async move {
            cut_stream(vec![
                json!({"type":"response.output_text.delta","delta":"partial"}),
            ])
        }
    }))
    .await;
    let result = models
        .request(input(
            "managed-root",
            "managed-root",
            "managed/fixture/model",
            Arc::new(Budget::default()),
        ))
        .await;
    assert!(
        matches!(&result, Err(Error::Model { code, .. }) if code == "managed_inference_stream_interrupted"),
        "{:?}",
        result.err()
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    models.shutdown().await;
    server.abort();
}
/// INF-26: a computer that reached our own daily limit was told the model is
/// overloaded (production, 2026-12-30).
#[tokio::test]
async fn our_own_daily_limit_is_never_called_an_overload() {
    use axum::routing::post;
    use zuse_protocol::failure_class::FailureClass;
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let (models, server) = managed_models(post(move || {
        count.fetch_add(1, Ordering::SeqCst);
        async {
            (
                axum::http::StatusCode::TOO_MANY_REQUESTS,
                Json(json!({"error":"inference_computer_spend_limit"})),
            )
        }
    }))
    .await;
    let request = input(
        "managed-root",
        "managed-root",
        "managed/fixture/model",
        Arc::new(Budget::default()),
    );
    let said = models.request(request).await.err().unwrap().to_string();
    assert!(said.contains("Zuse credits"), "{said}");
    assert_ne!(FailureClass::classify(&said), FailureClass::ModelCapacity);
    assert_eq!(calls.load(Ordering::SeqCst), 1, "asked once");
    models.shutdown().await;
    server.abort();
}
// INF-14: refusals are never retried, and a transport failure is retried at
// most twice.
#[tokio::test]
async fn managed_refusals_are_not_retried_and_transport_retries_are_bounded() {
    use axum::routing::post;
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let (models, server) = managed_models(post(move || {
        let attempt = count.fetch_add(1, Ordering::SeqCst);
        async move {
            use axum::response::IntoResponse;
            if attempt == 0 {
                // Even behind a gateway status, a refusal is final.
                (
                    axum::http::StatusCode::SERVICE_UNAVAILABLE,
                    Json(json!({"error":{"code":"cloud_usage_cap_reached"}})),
                )
                    .into_response()
            } else {
                cut_stream(vec![])
            }
        }
    }))
    .await;
    let request = input(
        "managed-root",
        "managed-root",
        "managed/fixture/model",
        Arc::new(Budget::default()),
    );
    assert!(matches!(
        models.request(request.clone()).await,
        Err(Error::Paused(_))
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(models.request(request).await.is_err());
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    models.shutdown().await;
    server.abort();
}

/// ZUSE-303: on a credit model that cannot view images, an image message
/// failed before reaching the server (`unsupported_images`), and so did
/// every later message of the chat, because the image stays in its history.
/// Both turns now reach the model, the image as a note; a model the catalog
/// marks as viewing images still receives it.
#[tokio::test]
async fn an_image_never_fails_a_credit_model_turn_or_the_turns_after_it() {
    use axum::routing::post;
    let bodies = Arc::new(Mutex::new(Vec::<Value>::new()));
    let seen = bodies.clone();
    let row = |id: &str, images: bool| {
        json!({"id":id,"label":id,"contextWindowTokens":100000,"maxOutputTokens":100,"reasoning":[],
            "inputMicrosPerMillion":1000000,"outputMicrosPerMillion":2000000,"images":images})
    };
    let catalog = json!({"data":[row("fixture/model", false), row("fixture/vision", true)]});
    let router = Router::new()
        .route(
            "/v1/inference/models",
            get(move || {
                let catalog = catalog.clone();
                async move { Json(catalog) }
            }),
        )
        .route(
            "/v1/inference/responses",
            post(move |Json(body): Json<Value>| {
                let seen = seen.clone();
                async move {
                    use axum::response::IntoResponse;
                    // The server's own rule: inline images only for a model
                    // marked as viewing them.
                    let image = body.to_string().contains("input_image");
                    lock(&seen).push(body.clone());
                    if image && body["model"] != "fixture/vision" {
                        return (
                            axum::http::StatusCode::BAD_REQUEST,
                            Json(json!({"error":{"code":"unsupported_inference_input"}})),
                        )
                            .into_response();
                    }
                    completed_stream("ok")
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let source = Arc::new(Source {
        rows: Mutex::new(vec![]),
        mismatch: AtomicBool::new(false),
        lifetime: CancellationToken::new(),
    });
    let models = HarnessModels::configured(
        source,
        Arc::new(NativeTransport::new().unwrap()),
        [String::new(), String::new()],
    )
    .unwrap();
    models
        .set_hosted_managed_inference(
            "computer".into(),
            origin,
            Arc::new(crate::harness_managed::FixtureGrant),
            CancellationToken::new(),
        )
        .unwrap();
    // The image message, as the runtime builds it from an attachment.
    let image_turn = zuse_harness::Mail {
        id: "m1".into(),
        text: "What is in [Image 1]?".into(),
        images: vec![zuse_harness::Image {
            media_type: "image/png".into(),
            data: "aW1hZ2UtYnl0ZXM=".into(),
            path: Some("/home/zuse/uploads/Image_1.png".into()),
        }],
    }
    .message();
    let reply = zuse_harness::Message::text(zuse_harness::Role::Assistant, "ok");
    let next_turn = zuse_harness::Message::text(zuse_harness::Role::User, "Thanks, and now?");
    for (model, history) in [
        ("managed/fixture/model", vec![image_turn.clone()]),
        (
            "managed/fixture/model",
            vec![image_turn.clone(), reply.clone(), next_turn.clone()],
        ),
        ("managed/fixture/vision", vec![image_turn.clone()]),
    ] {
        let mut request = input(
            "managed-root",
            "managed-root",
            model,
            Arc::new(Budget::default()),
        );
        request.messages = Arc::new(history);
        let output = models
            .request(request)
            .await
            .unwrap_or_else(|error| panic!("{model} turn failed: {error}"));
        assert_eq!(output.text, "ok");
    }
    let bodies = lock(&bodies).clone();
    assert_eq!(bodies.len(), 3, "every turn reached the server once");
    for body in &bodies[..2] {
        let wire = body.to_string();
        assert!(
            !wire.contains("aW1hZ2UtYnl0ZXM="),
            "image bytes sent: {wire}"
        );
        assert!(wire.contains(
            "[Image not shown: fixture/model can't view images. Saved at /home/zuse/uploads/Image_1.png."
        ));
        assert!(wire.contains("What is in [Image 1]?"));
    }
    assert!(bodies[1].to_string().contains("Thanks, and now?"));
    let vision = bodies[2].to_string();
    assert!(vision.contains("data:image/png;base64,aW1hZ2UtYnl0ZXM="));
    assert!(!vision.contains("Image not shown"));
    models.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn cli_credentials_reuse_provider_discovery_and_forward_model_ids() {
    let fixture = Fixture::new().await;
    let mut access =
        ModelAccess::cli("codex", "token-a".into(), false, None, Some("account")).unwrap();
    assert!(
        access
            .catalog_url
            .as_ref()
            .unwrap()
            .contains("/codex/models?client_version=")
    );
    access.catalog_url = Some(fixture.models.transport.endpoints[0].clone());
    let models = discover(&fixture.models.transport.http, &access, "")
        .await
        .unwrap();
    assert!(models.iter().any(|m| m.id == "chatgpt/alpha"));
    fixture
        .models
        .request(input(
            "root",
            "root",
            "chatgpt/alpha",
            Arc::new(Budget::default()),
        ))
        .await
        .unwrap();
    assert_eq!(lock(&fixture.wire.calls)[0].1, "alpha");
    let proxy = ModelAccess::cli(
        "grok",
        "ticket".into(),
        true,
        Some("https://proxy.invalid/v1"),
        None,
    )
    .unwrap();
    assert_eq!(
        proxy.route.unwrap().endpoint,
        "https://proxy.invalid/v1/chat/completions"
    );
}

#[test]
fn api_inventory_only_lists_chat_models() {
    let ids = "gpt-future o3 text-embedding-3-small whisper-1 tts-1 gpt-image-1 omni-moderation-latest gpt-audio gpt-transcribe gpt-realtime gpt-3.5-turbo-instruct davinci-002";
    let models = inventory(
        Provider::Chatgpt,
        json!({"data":ids.split_whitespace().map(|id| json!({"id":id})).collect::<Vec<_>>()}),
    )
    .unwrap();
    assert_eq!(
        models.into_iter().map(|m| m.id).collect::<Vec<_>>(),
        ["chatgpt/gpt-future", "chatgpt/o3"]
    );
}
#[tokio::test]
async fn credit_models_are_listed_beside_hosted_subscription_models() {
    let router = Router::new().route(
        "/v1/inference/models",
        get(|| async {
            Json(json!({"data":[{"id":"kimi-k2.6","label":"Kimi K2.6","contextWindowTokens":100000,"maxOutputTokens":100,"reasoning":[],"inputMicrosPerMillion":1000000,"outputMicrosPerMillion":2000000}]}))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let source = || {
        Arc::new(Source {
            rows: Mutex::new(vec![]),
            mismatch: AtomicBool::new(false),
            lifetime: CancellationToken::new(),
        })
    };
    let models = HarnessModels::configured(
        source(),
        Arc::new(NativeTransport::new().unwrap()),
        [String::new(), String::new()],
    )
    .unwrap();
    // A computer with subscription brokers (native models) that also
    // runs credit models.
    models.install_hosted(source()).unwrap();
    models
        .set_hosted_managed_inference(
            "computer".into(),
            origin,
            Arc::new(crate::harness_managed::FixtureGrant),
            CancellationToken::new(),
        )
        .unwrap();
    let listed = models
        .models(false, &CancellationToken::new())
        .await
        .unwrap();
    assert!(
        listed.iter().any(|m| m.id == "managed/kimi-k2.6"),
        "credit models missing: {:?}",
        listed.iter().map(|m| &m.id).collect::<Vec<_>>()
    );
    models.shutdown().await;
    server.abort();
}

/// ROLL-13: one provider's list failing never hides behind another's: the
/// list still loads (2026-12-17: ChatGPT's failed, Grok's listed, and a
/// ChatGPT turn said only "model unavailable"), the failure is kept with its
/// code for the turn to name, and it clears once the list loads. A list well
/// past the old 2 MiB limit still loads.
#[tokio::test]
async fn a_failed_provider_list_is_named_not_masked_by_another_provider() {
    use axum::response::IntoResponse;
    let failing = Arc::new(AtomicBool::new(true));
    let fail = failing.clone();
    let router = Router::new()
        .route(
            "/openai",
            get(move || {
                let fail = fail.clone();
                async move {
                    if fail.load(Ordering::SeqCst) {
                        return (axum::http::StatusCode::SERVICE_UNAVAILABLE, "busy").into_response();
                    }
                    // About 3 MiB, like a list whose models carry long instructions.
                    let padding = "x".repeat(3 * 1024 * 1024);
                    Json(json!({"models":[{"slug":"alpha","visibility":"list","base_instructions":padding}]})).into_response()
                }
            }),
        )
        .route("/xai", get(|| async { Json(json!({"data":[{"id":"gamma"}]})) }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let source = Arc::new(Source {
        rows: Mutex::new(vec![
            row("a", Provider::Chatgpt, true),
            row("g", Provider::Supergrok, true),
        ]),
        mismatch: AtomicBool::new(false),
        lifetime: CancellationToken::new(),
    });
    let models = HarnessModels::configured(
        source,
        Arc::new(MockWire::default()),
        [
            format!("http://{address}/openai"),
            format!("http://{address}/xai"),
        ],
    )
    .unwrap();
    let cancel = CancellationToken::new();
    let listed = models.models(false, &cancel).await.unwrap();
    assert!(listed.iter().all(|m| !m.id.starts_with("chatgpt/")));
    assert!(listed.iter().any(|m| m.id == "supergrok/gamma"));
    let reason = models
        .catalog_failure("chatgpt/alpha")
        .expect("the failure is kept");
    assert!(reason.contains("503"), "{reason}");
    assert_eq!(models.catalog_failure("supergrok/gamma"), None);
    failing.store(false, Ordering::SeqCst);
    let listed = models.models(true, &cancel).await.unwrap();
    assert!(listed.iter().any(|m| m.id == "chatgpt/alpha"));
    assert_eq!(models.catalog_failure("chatgpt/alpha"), None);
    models.shutdown().await;
    server.abort();
}
/// ROLL-14: a list that can't be read (here every read fails, as on a
/// computer whose network is not back yet) never decides that a model may
/// not run: the request goes out and the provider answers. A connection that
/// does list the model still goes first, and a list read before stays good.
#[tokio::test]
async fn an_unread_list_never_stops_a_request() {
    let fixture = Fixture::new().await;
    let ask = |models: &HarnessModels| {
        let models = models.clone();
        async move {
            let input = input("root", "root", "chatgpt/alpha", Arc::new(Budget::default()));
            models.request(input).await
        }
    };
    let expire = |id: &str| {
        let slot = fixture.models.transport.slot(id).unwrap();
        async move {
            let mut cache = slot.lock().await;
            cache.loaded = None;
            cache.error_until = None;
        }
    };
    let used = || {
        lock(&fixture.wire.calls)
            .drain(..)
            .map(|(id, _)| id)
            .collect::<Vec<_>>()
    };
    let cancel = CancellationToken::new();
    // Read once, then no read works any more.
    let before = fixture.models.models(false, &cancel).await.unwrap();
    fixture.down.store(true, Ordering::Release);
    expire("a").await;
    expire("b").await;
    let after = fixture.models.models(false, &cancel).await.unwrap();
    assert_eq!(
        before.iter().map(|m| &m.id).collect::<Vec<_>>(),
        after.iter().map(|m| &m.id).collect::<Vec<_>>(),
        "the list read before stays"
    );
    // Only the second connection has a list: it goes first.
    lock(&fixture.models.transport.caches).remove("a");
    ask(&fixture.models).await.expect("the listed one runs");
    assert_eq!(used(), ["b"]);
    fixture.models.remove_root("root");
    // No list at all: the request still goes out, on the preferred one.
    fixture.models.invalidate_catalog();
    ask(&fixture.models).await.expect("the request goes out");
    assert_eq!(used(), ["a"]);
}
/// A sign-in the provider no longer accepts (2026-12-17: the ChatGPT plan
/// changed and the stored login died): the list's 401 renews the sign-in
/// once and reads again. When the renewal works the models list; when it
/// can't, the failure says the sign-in needs reconnecting.
struct Renewing {
    renew_works: bool,
    renewed: AtomicUsize,
    token: Mutex<String>,
}
#[async_trait]
impl Accounts for Renewing {
    async fn list(&self) -> Result<Vec<Connection>, Error> {
        Ok(vec![row("a", Provider::Chatgpt, true)])
    }
    async fn reauthorize(&self, _: &str) -> Result<(), Error> {
        self.renewed.fetch_add(1, Ordering::SeqCst);
        if !self.renew_works {
            return Err(super::reauthorization_required());
        }
        *lock(&self.token) = "fresh".into();
        Ok(())
    }
    async fn credential(&self, id: &str) -> Result<Credential, Error> {
        Ok(Credential {
            connection_id: id.into(),
            provider: Provider::Chatgpt,
            access_token: lock(&self.token).clone(),
        })
    }
}
#[tokio::test]
async fn a_refused_sign_in_is_renewed_once_then_named_for_reconnect() {
    use axum::response::IntoResponse;
    let router = Router::new().route(
        "/openai",
        get(|headers: axum::http::HeaderMap| async move {
            if headers
                .get("authorization")
                .is_some_and(|value| value == "Bearer fresh")
            {
                Json(json!({"models":[{"slug":"alpha","visibility":"list"}]})).into_response()
            } else {
                (axum::http::StatusCode::UNAUTHORIZED, "token expired").into_response()
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    for renew_works in [true, false] {
        let source = Arc::new(Renewing {
            renew_works,
            renewed: AtomicUsize::new(0),
            token: Mutex::new("dead".into()),
        });
        let models = HarnessModels::configured(
            source.clone(),
            Arc::new(MockWire::default()),
            [
                format!("http://{address}/openai"),
                format!("http://{address}/xai"),
            ],
        )
        .unwrap();
        let listed = models.models(false, &CancellationToken::new()).await;
        assert_eq!(source.renewed.load(Ordering::SeqCst), 1, "renewed once");
        if renew_works {
            let listed = listed.expect("the renewed sign-in lists");
            assert!(listed.iter().any(|m| m.id == "chatgpt/alpha"));
            assert_eq!(models.catalog_failure("chatgpt/alpha"), None);
        } else {
            assert!(listed.is_err(), "nothing listed");
            let reason = models
                .catalog_failure("chatgpt/alpha")
                .expect("the refusal is kept");
            assert!(
                reason.contains("model_reauthorization_required"),
                "{reason}"
            );
        }
        models.shutdown().await;
    }
    server.abort();
}
