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
            "chatgpt" | "supergrok" | "local" | "cloud"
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
        let entered = started.clone();
        let resume = release.clone();
        let router=Router::new().route("/openai",get(move |headers:HeaderMap|{
            let calls=calls.clone();let gate=gated.clone();let started=entered.clone();let release=resume.clone();
            async move {
                let token=headers.get("authorization").unwrap().to_str().unwrap();assert!(matches!(token,"Bearer token-a"|"Bearer token-b"|"Bearer token-limited"));
                calls.fetch_add(1,Ordering::SeqCst);started.notify_one();if gate.load(Ordering::Acquire){release.notified().await;}
                let mut rows=vec![json!({"slug":"beta","visibility":"list"}),json!({"slug":"hidden","visibility":"hide"}),json!({"slug":"bad/id","visibility":"list"})];
                if token!="Bearer token-limited" {rows.push(json!({"slug":"alpha","display_name":"Alpha","visibility":"list","context_window":32000,"auto_compact_token_limit":24000,"effective_context_window_percent":95.5}));}
                Json(json!({"models":rows}))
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
async fn managed_wire_forwards_tools_and_never_automatically_retries() {
    use axum::routing::post;
    use zuse_harness::{ToolCategory, ToolDefinition};
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let router = Router::new()
        .route("/v1/inference/models",get(|| async {Json(json!({"data":[{"id":"fixture/model","label":"Fixture","contextWindowTokens":100000,"maxOutputTokens":100,"reasoning":[],"inputMicrosPerMillion":1000000,"outputMicrosPerMillion":2000000}]}))}))
        .route("/v1/inference/responses",post(move |headers:HeaderMap,Json(body):Json<Value>| {
            let count=count.clone(); async move {
                assert!(headers.contains_key("x-zuse-request-id"));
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
    let directory = tempfile::tempdir().unwrap();
    let account = crate::account::Account::fixture_signed_in(
        directory.path(),
        origin.clone(),
        "managed-user",
    );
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
    assert!(
        models
            .transport
            .managed
            .set(crate::harness_managed::ManagedModels::new(account, origin, None).unwrap())
            .is_ok()
    );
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
    assert!(models.request(request.clone()).await.is_err());
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(models.request(request.clone()).await.is_err());
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert!(models.request(request).await.is_ok());
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    models.shutdown().await;
    server.abort();
}

#[test]
fn credit_copies_yield_to_the_users_own_sign_in() {
    let model = |id: &str, label: &str| HarnessModel {
        description: None,
        reasoning_levels: None,
        id: id.into(),
        label: label.into(),
        context_window_tokens: None,
        auto_compact_token_limit: None,
        effective_context_window_percent: None,
    };
    let local = [model("local/codex/gpt-6.1", "GPT-6.1")];
    let managed = vec![
        model("managed/gpt-6.1", "GPT-6.1"),
        model("managed/claude-sonnet-5", "Claude Sonnet 5"),
        model("managed/deepseek-v4.1", "DeepSeek V4.1"),
    ];
    let kept: Vec<_> = super::prefer_sign_ins(managed, &local)
        .into_iter()
        .map(|m| m.id)
        .collect();
    // Signed in to Codex: its models run on that plan. Without Claude Code,
    // Claude stays available on credits, as do credit-only makers.
    assert_eq!(kept, ["managed/claude-sonnet-5", "managed/deepseek-v4.1"]);
}

struct HostedFixture;
#[async_trait]
impl HostedModels for HostedFixture {
    async fn models(&self, _: bool) -> Result<Vec<HarnessModel>, Error> {
        Ok(vec![HarnessModel {
            id: "cloud/codex/future-model".into(),
            label: "Future".into(),
            description: None,
            reasoning_levels: None,
            context_window_tokens: Some(128000),
            auto_compact_token_limit: None,
            effective_context_window_percent: None,
        }])
    }
    async fn credential(
        &self,
        id: &str,
    ) -> Result<(String, zuse_harness::transport::Credential), Error> {
        let model = id
            .strip_prefix("cloud/codex/")
            .ok_or(Error::AccountsUnavailable)?;
        Ok((
            model.into(),
            zuse_harness::transport::Credential {
                connection_id: "hosted".into(),
                access_token: "token-hosted".into(),
                authorization_generation: 1,
                route: Route::subscription("chatgpt")?,
            },
        ))
    }
}
#[tokio::test]
async fn hosted_inventory_and_execution_use_sealed_source_and_preserve_model_id() {
    let fixture = Fixture::new().await;
    fixture
        .models
        .install_hosted(Arc::new(HostedFixture))
        .unwrap();
    let models = fixture
        .models
        .models(false, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].id, "cloud/codex/future-model");
    fixture
        .models
        .request(input(
            "root",
            "agent",
            &models[0].id,
            Arc::new(Budget::default()),
        ))
        .await
        .unwrap();
    assert_eq!(
        *lock(&fixture.wire.calls),
        vec![("hosted".into(), "future-model".into())]
    );
    assert_eq!(fixture.http_calls.load(Ordering::SeqCst), 0);
}
