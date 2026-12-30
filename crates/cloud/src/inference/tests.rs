use super::*;
use axum::{Router, routing::post};
use std::{collections::HashMap, sync::Mutex};

fn model() -> Model {
    Model {
        id: "fixture/model".into(),
        upstream: None,
        label: "Fixture model".into(),
        context_window_tokens: 100_000,
        max_output_tokens: 100,
        input_micros_per_million: 1_000_000,
        output_micros_per_million: 2_000_000,
        price_version: "fixture-v1".into(),
        reasoning: vec!["max".into()],
        plan_only: false,
        images: false,
        cache: None,
    }
}
fn tokens(input: u64, output: u64) -> Tokens {
    Tokens {
        input,
        output,
        ..Tokens::default()
    }
}
fn body() -> Value {
    json!({"model":"fixture/model","stream":true,"input":[{"role":"user","content":"Read README"}],"tools":[{"type":"function","name":"read_file","parameters":{"type":"object","properties":{"path":{"type":"string"}},"required":["path"],"additionalProperties":false}}],"max_output_tokens":100,"reasoning":{"effort":"max"}})
}
#[derive(Default)]
struct FakeLedger {
    ids: Mutex<HashMap<String, i64>>,
    outcomes: Mutex<Vec<Option<i64>>>,
    plans: Mutex<Vec<bool>>,
    states: Mutex<Vec<String>>,
    /// What [`Ledger::kept`] answers.
    kept: u64,
    refuse: bool,
    complete_delay: Duration,
    reconcile_delay: Duration,
}
#[async_trait::async_trait]
impl Ledger for FakeLedger {
    async fn admit(&self, admission: Admission<'_>) -> Result<(), ApiError> {
        if self.refuse {
            return Err(ApiError::forbidden("shared_credit_exhausted"));
        }
        let mut ids = self.ids.lock().unwrap();
        if ids.contains_key(admission.id) {
            return Err(ApiError::conflict("inference_request_already_exists"));
        }
        ids.insert(admission.id.into(), admission.estimate);
        self.plans.lock().unwrap().push(admission.plan);
        Ok(())
    }
    async fn streaming(&self, _: &str, _: &str) -> Result<(), ApiError> {
        self.states.lock().unwrap().push("streaming".into());
        Ok(())
    }
    async fn reconcile(&self, _: &str, _: &str) -> Result<(), ApiError> {
        if !self.reconcile_delay.is_zero() {
            tokio::time::sleep(self.reconcile_delay).await;
        }
        self.states.lock().unwrap().push("reconciliation".into());
        Ok(())
    }
    async fn complete(&self, _: &str, id: &str, usage: Usage) -> Result<(), ApiError> {
        if !self.complete_delay.is_zero() {
            tokio::time::sleep(self.complete_delay).await;
        }
        if usage.charge_micros > self.ids.lock().unwrap()[id] {
            return Err(ApiError::unavailable("inference_usage_exceeds_reservation"));
        }
        self.outcomes
            .lock()
            .unwrap()
            .push(Some(usage.charge_micros));
        Ok(())
    }
    async fn release(&self, _: &str, _: &str) -> Result<(), ApiError> {
        self.outcomes.lock().unwrap().push(None);
        Ok(())
    }
    async fn kept(&self, _: &str, _: &str, _: &str) -> Result<u64, ApiError> {
        Ok(self.kept)
    }
}
async fn fixture(
    status: StatusCode,
    content: &'static str,
) -> (
    Arc<Inference>,
    Arc<Mutex<Vec<Value>>>,
    tokio::task::JoinHandle<()>,
) {
    let seen = Arc::new(Mutex::new(vec![]));
    let captured = seen.clone();
    let router = Router::new().route(
        "/responses",
        post(move |headers: HeaderMap, Json(value): Json<Value>| {
            let captured = captured.clone();
            async move {
                assert_eq!(headers["authorization"], "Bearer fixture-key");
                captured.lock().unwrap().push(value);
                (status, [("content-type", "text/event-stream")], content)
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let mut inference = Inference::new(
        "fixture-key".into(),
        vec![model()],
        Some(["account".into()].into()),
    )
    .unwrap();
    inference.endpoint = format!("http://{address}/responses");
    (Arc::new(inference), seen, task)
}
const SUCCESS: &str = "event: response.output_item.added\ndata: {\"type\":\"response.output_item.added\",\"item\":{\"type\":\"function_call\",\"name\":\"read_file\",\"call_id\":\"call_1\",\"arguments\":\"\"}}\n\nevent: response.function_call_arguments.delta\ndata: {\"type\":\"response.function_call_arguments.delta\",\"delta\":\"{\\\"path\\\":\\\"README.md\\\"}\"}\n\nevent: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":10,\"output_tokens\":5}}}\n\n";

#[tokio::test]
async fn full_tool_surface_stream_and_billing() {
    let (inference, seen, task) = fixture(StatusCode::OK, SUCCESS).await;
    let ledger = Arc::new(FakeLedger::default());
    let request = body();
    let response = inference
        .execute(
            ledger.clone(),
            "account".into(),
            "request-1".into(),
            "chat".into(),
            request.clone(),
            None,
        )
        .await
        .unwrap();
    let bytes = axum::body::to_bytes(response.into_body(), BODY_LIMIT)
        .await
        .unwrap();
    assert_eq!(&bytes[..], SUCCESS.as_bytes());
    assert_eq!(seen.lock().unwrap()[0]["tools"], request["tools"]);
    assert_eq!(seen.lock().unwrap()[0]["store"], false);
    assert_eq!(*ledger.outcomes.lock().unwrap(), vec![Some(20)]);
    task.abort();
}
#[tokio::test]
async fn duplicate_execution_never_dispatches_twice() {
    let (inference, seen, task) = fixture(StatusCode::OK, SUCCESS).await;
    let ledger = Arc::new(FakeLedger::default());
    let response = inference
        .clone()
        .execute(
            ledger.clone(),
            "account".into(),
            "same".into(),
            "chat".into(),
            body(),
            None,
        )
        .await
        .unwrap();
    let _ = axum::body::to_bytes(response.into_body(), BODY_LIMIT)
        .await
        .unwrap();
    let error = inference
        .execute(
            ledger,
            "account".into(),
            "same".into(),
            "chat".into(),
            body(),
            None,
        )
        .await
        .err()
        .unwrap();
    assert_eq!(error.status, StatusCode::CONFLICT);
    assert_eq!(seen.lock().unwrap().len(), 1);
    task.abort();
}
#[tokio::test]
async fn unauthorized_or_unfunded_requests_do_not_dispatch() {
    let (inference, seen, task) = fixture(StatusCode::OK, SUCCESS).await;
    let ledger = Arc::new(FakeLedger {
        refuse: true,
        ..Default::default()
    });
    assert!(
        inference
            .clone()
            .execute(
                ledger.clone(),
                "other".into(),
                "one".into(),
                "chat".into(),
                body(),
                None,
            )
            .await
            .is_err()
    );
    assert!(
        inference
            .execute(
                ledger,
                "account".into(),
                "two".into(),
                "chat".into(),
                body(),
                None,
            )
            .await
            .is_err()
    );
    assert!(seen.lock().unwrap().is_empty());
    task.abort();
}
#[tokio::test]
async fn interrupted_stream_retains_hold_for_reconciliation() {
    let (inference, _, task) = fixture(
        StatusCode::OK,
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"partial\"}\n\n",
    )
    .await;
    let ledger = Arc::new(FakeLedger::default());
    let response = inference
        .execute(
            ledger.clone(),
            "account".into(),
            "one".into(),
            "chat".into(),
            body(),
            None,
        )
        .await
        .unwrap();
    let bytes = axum::body::to_bytes(response.into_body(), BODY_LIMIT)
        .await
        .unwrap();
    assert!(String::from_utf8_lossy(&bytes).contains("inference_stream_interrupted"));
    assert!(ledger.outcomes.lock().unwrap().is_empty());
    assert!(
        ledger
            .states
            .lock()
            .unwrap()
            .contains(&"reconciliation".into())
    );
    task.abort();
}
#[tokio::test]
async fn finished_response_without_usage_reconciles_silently() {
    let (inference, _, task) = fixture(
        StatusCode::OK,
        "data: {\"type\":\"response.completed\",\"response\":{}}\n\n",
    )
    .await;
    let ledger = Arc::new(FakeLedger::default());
    let response = inference
        .execute(
            ledger.clone(),
            "account".into(),
            "one".into(),
            "chat".into(),
            body(),
            None,
        )
        .await
        .unwrap();
    let bytes = axum::body::to_bytes(response.into_body(), BODY_LIMIT)
        .await
        .unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("response.completed"));
    assert!(!text.contains("event: error"), "{text}");
    assert!(ledger.outcomes.lock().unwrap().is_empty());
    assert!(
        ledger
            .states
            .lock()
            .unwrap()
            .contains(&"reconciliation".into())
    );
    task.abort();
}
#[tokio::test]
async fn upstream_rejection_releases_hold_without_leaking_body() {
    let (inference, _, task) = fixture(StatusCode::UNAUTHORIZED, "sensitive upstream error").await;
    let ledger = Arc::new(FakeLedger::default());
    let response = inference
        .execute(
            ledger.clone(),
            "account".into(),
            "one".into(),
            "chat".into(),
            body(),
            None,
        )
        .await
        .unwrap();
    let bytes = axum::body::to_bytes(response.into_body(), BODY_LIMIT)
        .await
        .unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("sensitive"));
    assert_eq!(*ledger.outcomes.lock().unwrap(), vec![None]);
    task.abort();
}
#[test]
fn fragmented_sse_and_crlf_preserve_usage() {
    let mut accounting = stream::Accounting::default();
    let wire = SUCCESS.replace('\n', "\r\n");
    for chunk in wire.as_bytes().chunks(3) {
        accounting.push(chunk).unwrap();
    }
    assert_eq!(accounting.usage, Some(tokens(10, 5)));
    assert!(
        accounting
            .push(b"data: {\"type\":\"response.completed\"}\n\n")
            .is_ok()
    );
}
#[test]
fn validation_rejects_unpriced_and_server_executed_features() {
    for (key, value) in [
        ("previous_response_id", json!("stored")),
        ("store", json!(true)),
        ("max_output_tokens", json!(101)),
        ("reasoning", json!({"effort":"unknown"})),
        ("tools", json!([{"type":"web_search"}])),
        (
            "input",
            json!([{"type":"input_image","image_url":"https://example.test/image"}]),
        ),
    ] {
        let mut request = body();
        request[key] = value;
        assert!(catalog::prepare(request, &[model()]).is_err(), "{key}");
    }
    assert_eq!(model().cost(tokens(10, 5)).unwrap(), 20);
    let mut free = model();
    free.input_micros_per_million = 0;
    free.output_micros_per_million = 0;
    assert_eq!(catalog::prepare(body(), &[free]).unwrap().2, 1);
}
/// The file tools of every released computer declare `u64::MAX` as their
/// largest offset, and GPT-6 Luna refused the whole turn for it (INF-17).
#[test]
fn a_limit_too_large_to_mean_anything_is_not_sent_upstream() {
    let mut request = body();
    request["tools"][0]["parameters"]["properties"] = json!({
        "offset":{"type":"integer","minimum":0,"maximum":u64::MAX,"default":0},
        "limit":{"type":"integer","minimum":1,"maximum":2000},
        "maximum":{"type":"string"},
        "ranges":{"type":"array","items":{"anyOf":[{"type":"integer","maximum":u64::MAX},{"type":"null"}]}}
    });
    let (sent, _, _) = catalog::prepare(request, &[model()]).unwrap();
    assert_eq!(
        sent["tools"][0]["parameters"]["properties"],
        json!({
            "offset":{"type":"integer","minimum":0,"default":0},
            "limit":{"type":"integer","minimum":1,"maximum":2000},
            "maximum":{"type":"string"},
            "ranges":{"type":"array","items":{"anyOf":[{"type":"integer"},{"type":"null"}]}}
        })
    );
}
/// Inline images reach only a model the catalog marks as viewing them, and
/// only as data URLs (ZUSE-303).
#[test]
fn inline_images_are_accepted_only_for_a_model_that_views_them() {
    let with = |url: &str| {
        let mut request = body();
        request["input"] = json!([{"role":"user","content":[
            {"type":"input_text","text":"What is this?"},
            {"type":"input_image","image_url":url}]}]);
        request
    };
    let data = "data:image/png;base64,aW1hZ2U=";
    let vision = Model {
        images: true,
        ..model()
    };
    assert!(catalog::prepare(with(data), &[model()]).is_err());
    assert!(catalog::prepare(with(data), &[vision.clone()]).is_ok());
    assert!(catalog::prepare(with("https://example.test/image"), &[vision.clone()]).is_err());
    // A tool result's image counts the same.
    let mut request = body();
    request["input"] = json!([{"type":"function_call_output","call_id":"c","output":[
        {"type":"input_image","image_url":data}]}]);
    assert!(catalog::prepare(request.clone(), &[model()]).is_err());
    assert!(catalog::prepare(request, &[vision]).is_ok());
    // The flag is off unless the operator sets it, and is listed when on.
    let models: Vec<Model> = serde_json::from_value(json!([
        {"id":"a","label":"A","contextWindowTokens":10,"maxOutputTokens":1,"inputMicrosPerMillion":1,"outputMicrosPerMillion":1,"priceVersion":"v"},
        {"id":"b","label":"B","contextWindowTokens":10,"maxOutputTokens":1,"inputMicrosPerMillion":1,"outputMicrosPerMillion":1,"priceVersion":"v","images":true}
    ]))
    .unwrap();
    assert!(!models[0].images && models[1].images);
    // The provider's name for a model stays on the server.
    let named: Model = serde_json::from_value(json!({"id":"a","upstream":"maker/a","label":"A","contextWindowTokens":10,"maxOutputTokens":1,"inputMicrosPerMillion":1,"outputMicrosPerMillion":1,"priceVersion":"v"})).unwrap();
    assert_eq!((named.upstream(), models[0].upstream()), ("maker/a", "a"));
    assert!(
        serde_json::to_value(&named)
            .unwrap()
            .get("upstream")
            .is_none()
    );
    assert!(
        serde_json::to_value(&models[0])
            .unwrap()
            .get("images")
            .is_none()
    );
    assert_eq!(serde_json::to_value(&models[1]).unwrap()["images"], true);
}
/// A photo's file size is not its price: held as text, 3 MB filled the whole
/// context window and refused people whose credit covered it many times over.
#[test]
fn a_photo_is_held_at_the_price_of_a_picture_not_of_its_file() {
    let vision = Model {
        images: true,
        context_window_tokens: 1_000_000,
        ..model()
    };
    let with = |pictures: usize, bytes: usize, tool: bool| {
        let url = format!("data:image/jpeg;base64,{}", "A".repeat(bytes));
        let parts = vec![json!({"type":"input_image","image_url":url}); pictures];
        let mut request = body();
        request["input"] = if tool {
            json!([{"type":"function_call_output","call_id":"c","output":parts}])
        } else {
            json!([{"role":"user","content":parts}])
        };
        catalog::prepare(request, std::slice::from_ref(&vision))
            .unwrap()
            .2
    };
    for tool in [false, true] {
        assert_eq!(with(1, 3_000_000, tool), with(1, 30_000, tool));
        let picture = with(2, 3_000_000, tool) - with(1, 3_000_000, tool);
        let price = vision.cost(tokens(6_000, 0)).unwrap();
        assert!((price..=price + vision.cost(tokens(200, 0)).unwrap() + 1).contains(&picture));
    }
}
#[test]
fn inference_catalog_accepts_up_to_512_models() {
    let catalog = |size| {
        (0..size)
            .map(|index| Model {
                id: format!("fixture/model-{index}"),
                ..model()
            })
            .collect()
    };
    for size in [191, 512] {
        assert!(Inference::new("fixture".into(), catalog(size), Default::default()).is_ok());
    }
    assert!(Inference::new("fixture".into(), catalog(513), Default::default()).is_err());
}

#[test]
fn duplicate_models_and_invalid_prices_fail_closed() {
    assert!(Inference::new("fixture".into(), vec![model(), model()], Default::default()).is_err());
    let mut invalid = model();
    invalid.output_micros_per_million = u64::MAX;
    assert!(invalid.validate().is_err());
    let mut headers = HeaderMap::new();
    headers.append("x-zuse-request-id", "one".parse().unwrap());
    headers.append("x-zuse-request-id", "two".parse().unwrap());
    assert!(header(&headers, "x-zuse-request-id").is_err());
}

pub(crate) async fn subscription_fixture(pool: &sqlx::PgPool) {
    sqlx::raw_sql("CREATE TABLE api_entitlements(account_id text, kind text, offer_id text, provider text, provider_subscription_id text, status text, period_start bigint, paid_through bigint); CREATE TABLE api_cloud_billing_periods(account_id text, provider_subscription_id text, billing_provider text, plan_id text, period_start bigint, period_end bigint, status text DEFAULT 'active', price_catalog_version text DEFAULT 'machine-minutes-v1')")
        .execute(pool).await.unwrap();
}

pub(crate) async fn fixture_subscription(pool: &sqlx::PgPool, owner: &str, plan: &str, now: i64) {
    let offer = if plan == "cloud-max" {
        zuse_protocol::cloud_billing::plans::CLOUD_MAX_OFFER
    } else {
        zuse_protocol::cloud_billing::plans::CLOUD_OFFER
    };
    sqlx::query(
        "INSERT INTO api_entitlements VALUES($1,'cloud-workspace',$2,'stripe',$1,'active',$3,$4)",
    )
    .bind(owner)
    .bind(offer)
    .bind(now - 1_000)
    .bind(now + 3_600_000)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO api_cloud_billing_periods VALUES($1,$1,'stripe',$2,$3,$4)")
        .bind(owner)
        .bind(plan)
        .bind(now - 1_000)
        .bind(now + 3_600_000)
        .execute(pool)
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn postgres_execution_fence_limits_and_unadmitted_recovery() {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL")
        .expect("isolated localhost PostgreSQL required");
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("localhost" | "127.0.0.1" | "::1")
    ));
    let admin = sqlx::PgPool::connect(&url).await.unwrap();
    let schema = format!("inference_{}", uuid::Uuid::new_v4().simple());
    sqlx::raw_sql(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let mut scoped = reqwest::Url::parse(&url).unwrap();
    scoped
        .query_pairs_mut()
        .append_pair("options", &format!("-csearch_path={schema}"));
    let pool = sqlx::PgPool::connect(scoped.as_str()).await.unwrap();
    sqlx::raw_sql(MIGRATION).execute(&pool).await.unwrap();
    sqlx::raw_sql("CREATE TABLE zuse_brokeboy_model_requests(account_id text,request_id text)")
        .execute(&pool)
        .await
        .unwrap();
    let read_only = sqlx::postgres::PgPoolOptions::new()
        .after_connect(|connection, _| {
            Box::pin(async move {
                sqlx::query("SET default_transaction_read_only=on")
                    .execute(connection)
                    .await?;
                Ok(())
            })
        })
        .connect(scoped.as_str())
        .await
        .unwrap();
    let store = Store::from_pool(read_only).with_inference(
        Inference::new("fixture-key".into(), vec![model()], None).unwrap(),
        pool.clone(),
    );
    let ledger = ledger::Database(store.clone());
    sqlx::raw_sql(include_str!(
        "../../migrations/0096_cloud_inference_attribution.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql("CREATE TABLE zuse_workspace_model_policy(organization_id text PRIMARY KEY, revision bigint, allow_personal_keys boolean, allowed_models jsonb)").execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO zuse_inference_requests(account_id,request_id,chat_id,model,price_version,state,created_at,estimate_micros) VALUES('organization:policy','pending-policy','chat','fixture/model','v1','reserving',$1,100)")
        .bind(chrono::Utc::now().timestamp_millis()).execute(&pool).await.unwrap();
    // Pause at the reservation boundary. Withdrawal commits before billing
    // resumes, and dispatch must observe the persisted model's new policy.
    let (reserved, resume) = tokio::sync::oneshot::channel();
    let delayed = ledger::Database(store.clone());
    let pending = tokio::spawn(async move {
        resume.await.unwrap();
        delayed
            .dispatch("organization:policy", "pending-policy", None)
            .await
    });
    let mut policy = pool.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('policy',68150))")
        .execute(&mut *policy)
        .await
        .unwrap();
    sqlx::query("INSERT INTO zuse_workspace_model_policy VALUES('policy',1,true,'[\"managed/another-model\"]')").execute(&mut *policy).await.unwrap();
    reserved.send(()).unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        !pending.is_finished(),
        "dispatch must serialize with policy updates"
    );
    policy.commit().await.unwrap();
    assert_eq!(
        pending.await.unwrap().unwrap_err().code,
        "workspace_model_not_allowed"
    );
    let state: String = sqlx::query_scalar(
        "SELECT state FROM zuse_inference_requests WHERE request_id='pending-policy'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(state, "reserving");

    // Billing is disabled: admission must leave a recoverable execution fence,
    // and a duplicate must never start a second reservation attempt.
    assert_eq!(
        ledger
            .admit(Admission {
                owner: "account",
                id: "one",
                chat: "chat",
                model: &model(),
                estimate: 100,
                workload: None,
                plan: false,
            })
            .await
            .unwrap_err()
            .code,
        "cloud_billing_writes_disabled"
    );
    assert_eq!(
        ledger
            .admit(Admission {
                owner: "account",
                id: "one",
                chat: "chat",
                model: &model(),
                estimate: 100,
                workload: None,
                plan: false,
            })
            .await
            .unwrap_err()
            .status,
        StatusCode::CONFLICT
    );
    let row: (String, i64) = sqlx::query_as(
        "SELECT state,estimate_micros FROM zuse_inference_requests WHERE request_id='one'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(row, ("reservation_unknown".into(), 100));
    // Past the hold, but a late reservation could still exist: fence only.
    sqlx::query("UPDATE zuse_inference_requests SET created_at=$1")
        .bind(chrono::Utc::now().timestamp_millis() - lifecycle::HOLD_MS - 60_000)
        .execute(&pool)
        .await
        .unwrap();
    store.reconcile_inference().await.unwrap();
    let state: String =
        sqlx::query_scalar("SELECT state FROM zuse_inference_requests WHERE request_id='one'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(state, "admission_retired");
    assert_eq!(
        ledger
            .complete(
                "account",
                "one",
                Usage {
                    input_tokens: 1,
                    output_tokens: 1,
                    charge_micros: 3
                }
            )
            .await
            .unwrap_err()
            .code,
        "inference_request_closed"
    );
    // Once no hold can exist, the retired admission closes instead of retrying forever.
    sqlx::query(
        "UPDATE zuse_inference_requests SET created_at=0,next_attempt_at=0 WHERE request_id='one'",
    )
    .execute(&pool)
    .await
    .unwrap();
    store.reconcile_inference().await.unwrap();
    // Reconciliation never reopens a closed request.
    ledger.reconcile("account", "one").await.unwrap();
    let state: String =
        sqlx::query_scalar("SELECT state FROM zuse_inference_requests WHERE request_id='one'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(state, "released");
    assert!(
        ledger
            .complete(
                "account",
                "one",
                Usage {
                    input_tokens: 1,
                    output_tokens: 1,
                    charge_micros: 3
                }
            )
            .await
            .is_err()
    );

    assert_eq!(
        ledger
            .dispatch("account", "one", None)
            .await
            .unwrap_err()
            .code,
        "inference_admission_retired"
    );
    for n in 0..4 {
        sqlx::query("INSERT INTO zuse_inference_requests(account_id,request_id,chat_id,model,price_version,state,created_at,estimate_micros) VALUES('busy',$1,'chat','fixture','v1','dispatching',0,100)").bind(format!("active-{n}")).execute(&pool).await.unwrap();
    }
    assert_eq!(
        ledger
            .admit(Admission {
                owner: "busy",
                id: "new",
                chat: "chat",
                model: &model(),
                estimate: 100,
                workload: None,
                plan: false,
            })
            .await
            .unwrap_err()
            .status,
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(
        ledger
            .admit(Admission {
                owner: "busy",
                id: "active-0",
                chat: "chat",
                model: &model(),
                estimate: 100,
                workload: None,
                plan: false,
            })
            .await
            .unwrap_err()
            .status,
        StatusCode::CONFLICT
    );
    // Expiry must be checked after a blocking row lock, not before it.
    sqlx::query("INSERT INTO zuse_inference_requests(account_id,request_id,chat_id,model,price_version,state,created_at,estimate_micros) VALUES('account','expiry-lock','chat','fixture','v1','reserving',$1,100)").bind(chrono::Utc::now().timestamp_millis() - lifecycle::HOLD_MS + 100).execute(&pool).await.unwrap();
    let mut hold = pool.begin().await.unwrap();
    sqlx::query(
        "SELECT request_id FROM zuse_inference_requests WHERE request_id='expiry-lock' FOR UPDATE",
    )
    .fetch_one(&mut *hold)
    .await
    .unwrap();
    let waiting = ledger.clone();
    let dispatch =
        tokio::spawn(async move { waiting.dispatch("account", "expiry-lock", None).await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    hold.commit().await.unwrap();
    assert_eq!(
        dispatch.await.unwrap().unwrap_err().code,
        "inference_admission_retired"
    );
    // A second replica cannot reclaim a row while its advisory claim is held.
    sqlx::query("INSERT INTO zuse_inference_requests(account_id,request_id,chat_id,model,price_version,state,created_at,estimate_micros) VALUES('account','claim-lock','chat','fixture','v1','reconciliation',$1,100)").bind(chrono::Utc::now().timestamp_millis()-lifecycle::RECOVERY_GRACE_MS-1000).execute(&pool).await.unwrap();
    let mut claim = pool.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('account/claim-lock',87))")
        .execute(&mut *claim)
        .await
        .unwrap();
    store.reconcile_inference().await.unwrap();
    let attempt: i64 = sqlx::query_scalar(
        "SELECT next_attempt_at FROM zuse_inference_requests WHERE request_id='claim-lock'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(attempt, 0);
    claim.commit().await.unwrap();
    store.reconcile_inference().await.unwrap();
    let attempt: i64 = sqlx::query_scalar(
        "SELECT next_attempt_at FROM zuse_inference_requests WHERE request_id='claim-lock'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(attempt > 0);
    // Stalled accounting does not hold the account's request slots.
    sqlx::query(
        "UPDATE zuse_inference_requests SET state='reconciliation' WHERE account_id='busy'",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        ledger
            .admit(Admission {
                owner: "busy",
                id: "after-stall",
                chat: "chat",
                model: &model(),
                estimate: 100,
                workload: None,
                plan: false,
            })
            .await
            .unwrap_err()
            .code,
        "cloud_billing_writes_disabled"
    );
    // Failed settlement must retain its durable outcome for maintenance retry.
    sqlx::query("UPDATE zuse_inference_requests SET state='settling',actual_micros=20 WHERE request_id='one'").execute(&pool).await.unwrap();
    ledger.reconcile("account", "one").await.unwrap();
    let row: (String, i64) = sqlx::query_as(
        "SELECT state,actual_micros FROM zuse_inference_requests WHERE request_id='one'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(row, ("settling".into(), 20));
    // Authoritative usage is immutable, even when its cost needs reconciliation.
    sqlx::query("INSERT INTO zuse_inference_requests(account_id,request_id,chat_id,model,price_version,state,created_at,estimate_micros) VALUES('account','receipt','chat','fixture','v1','streaming',$1,100)").bind(chrono::Utc::now().timestamp_millis()).execute(&pool).await.unwrap();
    assert_eq!(
        ledger
            .complete(
                "account",
                "receipt",
                Usage {
                    input_tokens: 50,
                    output_tokens: 1,
                    charge_micros: 101
                }
            )
            .await
            .unwrap_err()
            .code,
        "inference_usage_exceeds_reservation"
    );
    assert!(
        ledger
            .complete(
                "account",
                "receipt",
                Usage {
                    input_tokens: 25,
                    output_tokens: 1,
                    charge_micros: 51
                }
            )
            .await
            .is_err()
    );
    let row:(String,i64,i64)=sqlx::query_as("SELECT state,input_tokens,actual_micros FROM zuse_inference_requests WHERE request_id='receipt'").fetch_one(&pool).await.unwrap();
    assert_eq!(row, ("reconciliation".into(), 50, 101));
    // Its text is what the provider keeps for this chat and model, for a while.
    for (chat, model, kept) in [
        ("chat", "fixture", 50),
        ("another", "fixture", 0),
        ("chat", "other", 0),
    ] {
        assert_eq!(ledger.kept("account", chat, model).await.unwrap(), kept);
    }
    sqlx::query("UPDATE zuse_inference_requests SET created_at=created_at-360000 WHERE request_id='receipt'").execute(&pool).await.unwrap();
    assert_eq!(ledger.kept("account", "chat", "fixture").await.unwrap(), 0);
    pool.close().await;
    sqlx::raw_sql(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
}

#[test]
fn managed_workspace_allowlist_is_exact_and_empty_is_unrestricted() {
    assert!(managed_model_allowed(&[], "fixture/model"));
    let allowed = vec!["fixture/model".into()];
    assert!(managed_model_allowed(&allowed, "fixture/model"));
    assert!(!managed_model_allowed(&allowed, "other/model"));
}

#[test]
fn terminal_accounting_stops_at_the_same_frame_for_every_chunk_layout() {
    for ending in ["\n\n", "\r\n\r\n", "\n\r\n", "\r\r", "\r\n\n"] {
        let first = format!(
            "data: {{\"type\":\"response.completed\",\"response\":{{\"usage\":{{\"input_tokens\":10,\"output_tokens\":5}}}}}}{ending}"
        );
        let wire = format!("{first}data: invalid trailing frame\n\n");
        for size in 1..=wire.len() {
            let mut accounting = stream::Accounting::default();
            for chunk in wire.as_bytes().chunks(size) {
                accounting.push(chunk).unwrap();
            }
            assert!(accounting.terminal);
            assert_eq!(accounting.usage, Some(tokens(10, 5)));
        }
    }
}

#[tokio::test]
async fn client_streams_close_before_slow_settlement_or_reconciliation() {
    for (wire, delay_billing) in [(SUCCESS, true), ("data: invalid\n\n", false)] {
        let (inference, _, server) = fixture(StatusCode::OK, wire).await;
        let ledger = Arc::new(FakeLedger {
            complete_delay: if delay_billing {
                Duration::from_secs(2)
            } else {
                Duration::ZERO
            },
            reconcile_delay: Duration::from_secs(2),
            ..Default::default()
        });
        let response = inference
            .clone()
            .execute(
                ledger,
                "account".into(),
                "slow".into(),
                "chat".into(),
                body(),
                None,
            )
            .await
            .unwrap();
        let bytes = tokio::time::timeout(
            Duration::from_secs(1),
            axum::body::to_bytes(response.into_body(), usize::MAX),
        )
        .await
        .unwrap()
        .unwrap();
        let text = String::from_utf8(bytes.to_vec()).unwrap();
        if delay_billing {
            assert!(text.contains("response.completed"));
            assert!(!text.contains("event: error"));
        } else {
            assert!(text.contains("event: error"));
        }
        assert_eq!(inference.slots.available_permits(), 32);
        server.abort();
    }
}

/// An upstream that streams `events` text deltas, one every `pace`, then a
/// completed frame with usage, counting the frames it produced. Dropping the
/// relay's upstream request stops it.
async fn paced_upstream(
    events: usize,
    pace: Duration,
) -> (
    Inference,
    Arc<std::sync::atomic::AtomicUsize>,
    tokio::task::JoinHandle<()>,
) {
    let produced = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = produced.clone();
    let router = Router::new().route(
        "/responses",
        post(move || {
            let counter = counter.clone();
            async move {
                let stream = futures::stream::unfold(0, move |n| {
                    let counter = counter.clone();
                    async move {
                        if n > events {
                            return None;
                        }
                        tokio::time::sleep(pace).await;
                        counter.fetch_add(1, Ordering::SeqCst);
                        let event = if n == events {
                            "data: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":10,\"output_tokens\":5}}}\n\n"
                        } else {
                            "data: {\"type\":\"response.output_text.delta\",\"delta\":\"x\"}\n\n"
                        };
                        Some((
                            Ok::<_, std::io::Error>(axum::body::Bytes::from_static(event.as_bytes())),
                            n + 1,
                        ))
                    }
                });
                ([("content-type", "text/event-stream")], Body::from_stream(stream))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let mut inference = Inference::new(
        "fixture-key".into(),
        vec![model()],
        Some(["account".into()].into()),
    )
    .unwrap();
    inference.endpoint = format!("http://{address}/responses");
    (inference, produced, server)
}

async fn settled(ledger: &FakeLedger) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !ledger
            .states
            .lock()
            .unwrap()
            .contains(&"reconciliation".into())
            && ledger.outcomes.lock().unwrap().is_empty()
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

/// What a request whose reader is gone was charged, once it is closed.
async fn closed(ledger: &FakeLedger) -> Option<i64> {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let outcomes = ledger.outcomes.lock().unwrap().clone();
            if let [outcome] = outcomes[..] {
                return outcome;
            }
            assert!(outcomes.is_empty(), "closed more than once: {outcomes:?}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap()
}

/// INF-1: a consumer that reads slowly (here it takes nothing for two
/// seconds, twice the old drop timeout) still receives the whole reply, and
/// only then is the verified usage charged.
#[tokio::test]
async fn a_slow_consumer_still_gets_the_whole_stream() {
    let (inference, _, server) = paced_upstream(32, Duration::from_millis(5)).await;
    let ledger = Arc::new(FakeLedger::default());
    let response = Arc::new(inference)
        .execute(
            ledger.clone(),
            "account".into(),
            "slow".into(),
            "chat".into(),
            body(),
            None,
        )
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    // Nothing is charged before the consumer has taken the reply.
    assert!(ledger.outcomes.lock().unwrap().is_empty());
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    assert_eq!(text.matches("response.output_text.delta").count(), 32);
    assert!(text.contains("response.completed"));
    assert!(!text.contains("event: error"), "{text}");
    settled(&ledger).await;
    assert_eq!(*ledger.outcomes.lock().unwrap(), vec![Some(20)]);
    server.abort();
}

/// INF-2: a consumer that disconnects mid-reply cancels upstream, and the
/// request is never charged: without terminal usage it reconciles and its
/// hold is released, as for any unverified work.
#[tokio::test]
async fn a_dropped_consumer_stops_upstream_and_is_not_charged() {
    let (inference, produced, server) = paced_upstream(400, Duration::from_millis(5)).await;
    let ledger = Arc::new(FakeLedger::default());
    let response = Arc::new(inference)
        .execute(
            ledger.clone(),
            "account".into(),
            "dropped".into(),
            "chat".into(),
            body(),
            None,
        )
        .await
        .unwrap();
    let mut body = response.into_body().into_data_stream();
    assert!(body.next().await.unwrap().is_ok());
    drop(body);
    // Its hold is released at once, not when it runs out.
    assert_eq!(
        closed(&ledger).await,
        None,
        "charged for undelivered output"
    );
    let stopped_at = produced.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        produced.load(Ordering::SeqCst),
        stopped_at,
        "upstream kept generating for a consumer that was gone"
    );
    assert!(
        stopped_at < 400,
        "upstream ran to the end ({stopped_at} frames)"
    );
    server.abort();
}

/// INF-24: a consumer that goes away while the model is silent cancels
/// upstream at once, not at the model's next word.
#[tokio::test]
async fn a_consumer_gone_while_the_model_is_silent_stops_upstream_at_once() {
    let (inference, _, server) = paced_upstream(4, Duration::from_secs(30)).await;
    let ledger = Arc::new(FakeLedger::default());
    let response = Arc::new(inference)
        .execute(
            ledger.clone(),
            "account".into(),
            "silent".into(),
            "chat".into(),
            body(),
            None,
        )
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    drop(response);
    assert_eq!(closed(&ledger).await, None);
    server.abort();
}

/// INF-24: the computer says that nobody reads a reply any more, or its
/// connection ends: that request is cut. A stopped reply is charged for what
/// was written, one whose reader was lost for nothing. A cancel of another
/// request changes nothing.
#[tokio::test]
async fn a_cancel_from_the_computer_or_its_connections_end_stops_upstream() {
    for by_id in [true, false] {
        let (inference, produced, server) = paced_upstream(400, Duration::from_millis(5)).await;
        let inference = Arc::new(inference);
        let ledger = Arc::new(FakeLedger::default());
        let requests = relay::OpenRequests::default();
        let answer = async |id: &str| {
            inference
                .clone()
                .execute(
                    ledger.clone(),
                    "account".into(),
                    id.into(),
                    "chat".into(),
                    body(),
                    None,
                )
                .await
                .unwrap()
        };
        let (seen, mut first_text) = mpsc::unbounded_channel();
        let delivered = tokio::spawn(relay::deliver(
            "stopped".into(),
            answer("stopped").await,
            requests.open("stopped"),
            move |reply| {
                let _ = seen.send(reply.data.len());
                async { true }
            },
        ));
        while first_text.recv().await.unwrap() == 0 {}
        requests.cancel("another");
        assert!(first_text.recv().await.is_some(), "cut by another's cancel");
        if by_id {
            requests.cancel("stopped");
        } else {
            drop(requests);
        }
        tokio::time::timeout(Duration::from_secs(1), delivered)
            .await
            .expect("the delivery ends at once")
            .unwrap();
        let charged = closed(&ledger).await;
        let stopped_at = produced.load(Ordering::SeqCst);
        assert!(stopped_at < 400, "upstream ran to the end");
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(produced.load(Ordering::SeqCst), stopped_at);
        if by_id {
            let whole = model()
                .cost(tokens(body().to_string().len() as u64, 100))
                .unwrap();
            assert!(
                charged.is_some_and(|it| 0 < it && it < whole),
                "{charged:?}"
            );
        } else {
            assert_eq!(charged, None);
        }
        server.abort();
    }
}

/// INF-24: a stopped reply is charged its input and what was written, never
/// more than was held; nothing when nothing was written, and never on the plan.
#[tokio::test]
async fn a_stopped_reply_costs_its_input_and_what_was_written() {
    let request = |plan, estimate| AdmittedRequest {
        owner: "account".into(),
        id: "stopped".into(),
        chat: "chat".into(),
        model: model(),
        plan,
        estimate,
        likely_input: catalog::likely_input(4_400, (1, 400)),
    };
    let ledger = FakeLedger::default();
    let mut written = stream::Accounting::default();
    let stopped = Stopped::default();
    stopped.set();
    assert!(
        request(false, 10_000)
            .cut(&ledger, &written, &stopped)
            .await
            .is_none()
    );
    for event in [
        json!({"type": "response.created", "response": {"id": "r"}}),
        json!({"type": "response.reasoning_summary_text.delta", "delta": "x".repeat(20)}),
        json!({"type": "response.output_text.delta", "delta": "x".repeat(12)}),
        json!({"type": "response.function_call_arguments.delta", "delta": "x".repeat(8)}),
    ] {
        written
            .push(format!("data: {event}\n\n").as_bytes())
            .unwrap();
    }
    let usage = request(false, 10_000)
        .cut(&ledger, &written, &stopped)
        .await
        .unwrap();
    // 4000 bytes of text and a picture; 40 bytes written.
    assert_eq!((usage.input_tokens, usage.output_tokens), (2_000, 10));
    assert_eq!(usage.charge_micros, 2_020);
    let held = request(false, 1_500)
        .cut(&ledger, &written, &stopped)
        .await
        .unwrap();
    assert_eq!(held.charge_micros, 1_500);
    let plan = request(true, 10_000)
        .cut(&ledger, &written, &stopped)
        .await
        .unwrap();
    assert_eq!(plan.charge_micros, 0);
    let lost = Stopped::default();
    assert!(
        request(false, 10_000)
            .cut(&ledger, &written, &lost)
            .await
            .is_none()
    );
    // Its chat's last request sent 1500 of these tokens a moment ago.
    let ledger = FakeLedger {
        kept: 1_500,
        ..FakeLedger::default()
    };
    let mut request = request(false, 10_000);
    request.model.cache = CACHE;
    let usage = request.cut(&ledger, &written, &stopped).await.unwrap();
    assert_eq!((usage.input_tokens, usage.charge_micros), (2_000, 670));
}

const CACHE: Option<catalog::CachePrice> = Some(catalog::CachePrice {
    read_micros_per_million: 100_000,
    write_micros_per_million: 1_250_000,
});

/// INF-27: text the provider kept from the request before is charged at its
/// price for that. The numbers are a real request's: 72,813 tokens in, of
/// which 71,759 were kept, and 100 out, billed to us at $0.0108.
#[test]
fn kept_text_is_charged_at_the_price_of_kept_text() {
    let sonnet = Model {
        context_window_tokens: 1_000_000,
        input_micros_per_million: 2_000_000,
        output_micros_per_million: 10_000_000,
        cache: Some(catalog::CachePrice {
            read_micros_per_million: 100_000,
            write_micros_per_million: 2_500_000,
        }),
        ..model()
    };
    let ended = |details: Value| {
        let mut accounting = stream::Accounting::default();
        let event = json!({"type": "response.completed", "response": {"usage": {
            "input_tokens": 72_813, "output_tokens": 100, "input_tokens_details": details,
        }}});
        accounting
            .push(format!("data: {event}\n\n").as_bytes())
            .unwrap();
        accounting.usage.unwrap()
    };
    let kept = ended(json!({"cached_tokens": 71_759, "cache_write_tokens": 1_052}));
    assert_eq!(sonnet.cost(kept).unwrap(), 10_810);
    // Said nothing, or nonsense: never more than the whole input.
    let new = ended(json!(null));
    assert_eq!(new, tokens(72_813, 100));
    assert_eq!(sonnet.cost(new).unwrap(), 146_626);
    let too_much = ended(json!({"cached_tokens": 80_000, "cache_write_tokens": 80_000}));
    assert_eq!((too_much.cached, too_much.written), (72_813, 0));
    // Without a cache price nothing changes.
    let unpriced = Model {
        cache: None,
        ..sonnet.clone()
    };
    assert_eq!(unpriced.cost(kept).unwrap(), 146_626);
    // The hold covers a request of which nothing was kept and all is written.
    let held = |cache| {
        let model = Model { cache, ..model() };
        catalog::prepare(body(), &[model]).unwrap().2
    };
    let output = 100 * 2;
    let written = ((held(None) - output) * 5 + 3) / 4;
    assert_eq!(held(CACHE) - output, written);
}

/// INF-3: a consumer that holds the reply open but never reads is gone after
/// the idle limit: upstream is cancelled, the reply ends in an error rather
/// than a clean end, and nothing is charged.
#[tokio::test]
async fn a_consumer_idle_past_the_limit_cancels_upstream() {
    let (mut inference, produced, server) = paced_upstream(400, Duration::from_millis(5)).await;
    inference.consumer_idle = Duration::from_millis(300);
    let ledger = Arc::new(FakeLedger::default());
    let response = Arc::new(inference)
        .execute(
            ledger.clone(),
            "account".into(),
            "idle".into(),
            "chat".into(),
            body(),
            None,
        )
        .await
        .unwrap();
    assert_eq!(closed(&ledger).await, None);
    let stopped_at = produced.load(Ordering::SeqCst);
    assert!(
        stopped_at < 400,
        "upstream ran to the end ({stopped_at} frames)"
    );
    assert!(
        axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .is_err()
    );
    server.abort();
}

/// Called by the native-wallet integration fixture with a funded organization.
pub(crate) async fn policy_withdrawal_during_reservation(store: Store, pool: &sqlx::PgPool) {
    sqlx::raw_sql(include_str!(
        "../../migrations/0096_cloud_inference_attribution.sql"
    ))
    .execute(pool)
    .await
    .unwrap();
    sqlx::raw_sql("CREATE TABLE IF NOT EXISTS zuse_workspace_model_policy(organization_id text PRIMARY KEY, revision bigint, allow_personal_keys boolean, allowed_models jsonb)").execute(pool).await.unwrap();
    let mut billing_block = pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE zuse_brokeboy_model_requests IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *billing_block)
        .await
        .unwrap();
    let pending = tokio::spawn(async move {
        ledger::Database(store)
            .admit(Admission {
                owner: "organization:policy",
                id: "withdrawn",
                chat: "chat",
                model: &model(),
                estimate: 100,
                workload: None,
                plan: false,
            })
            .await
    });
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let admitted: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_inference_requests WHERE request_id='withdrawn' AND state='reserving')").fetch_one(pool).await.unwrap();
            if admitted {break;}
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await.unwrap();
    assert!(!pending.is_finished());
    let mut policy = pool.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('policy',68150))")
        .execute(&mut *policy)
        .await
        .unwrap();
    sqlx::query("INSERT INTO zuse_workspace_model_policy VALUES('policy',1,true,'[\"managed/another-model\"]')").execute(&mut *policy).await.unwrap();
    policy.commit().await.unwrap();
    billing_block.commit().await.unwrap();
    assert_eq!(
        pending.await.unwrap().unwrap_err().code,
        "workspace_model_not_allowed"
    );
    let states: (String,String) = sqlx::query_as("SELECT i.state,b.state FROM zuse_inference_requests i JOIN zuse_brokeboy_model_requests b ON b.account_id=i.account_id AND b.request_id='inference:'||i.request_id WHERE i.request_id='withdrawn'").fetch_one(pool).await.unwrap();
    assert_eq!(states, ("released".into(), "released".into()));
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn organization_credits_require_the_organization_paid_plan() {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").expect("isolated PostgreSQL required");
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("localhost" | "127.0.0.1" | "::1")
    ));
    let admin = sqlx::PgPool::connect(&url).await.unwrap();
    let schema = format!("team_credits_{}", uuid::Uuid::new_v4().simple());
    sqlx::raw_sql(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let mut scoped = reqwest::Url::parse(&url).unwrap();
    scoped
        .query_pairs_mut()
        .append_pair("options", &format!("-csearch_path={schema}"));
    let pool = sqlx::PgPool::connect(scoped.as_str()).await.unwrap();
    subscription_fixture(&pool).await;
    let now = 1_000_000;
    fixture_subscription(&pool, "member", "cloud", now).await;
    let mut db = pool.acquire().await.unwrap();
    require_credit_eligible(&mut db, "member", now)
        .await
        .unwrap();
    assert_eq!(
        require_credit_eligible(&mut db, "organization:team", now)
            .await
            .unwrap_err()
            .code,
        "managed_inference_subscription_required"
    );
    fixture_subscription(&pool, "organization:team", "cloud-trial", now).await;
    // A trial may use credit models within its allowance.
    require_credit_eligible(&mut db, "organization:team", now)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE api_cloud_billing_periods SET plan_id='cloud' WHERE account_id='organization:team'",
    )
    .execute(&pool)
    .await
    .unwrap();
    require_credit_eligible(&mut db, "organization:team", now)
        .await
        .unwrap();
    assert!(
        require_credit_eligible(&mut db, "organization:team", now + 3_600_000)
            .await
            .is_err()
    );
    drop(db);
    pool.close().await;
    sqlx::raw_sql(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
}

#[tokio::test]
async fn upstream_payment_refusal_releases_hold_with_its_own_code() {
    let (inference, _, task) = fixture(
        StatusCode::PAYMENT_REQUIRED,
        "card_required: add a card at provider",
    )
    .await;
    let ledger = Arc::new(FakeLedger::default());
    let response = inference
        .execute(
            ledger.clone(),
            "account".into(),
            "one".into(),
            "chat".into(),
            body(),
            None,
        )
        .await
        .unwrap();
    let bytes = axum::body::to_bytes(response.into_body(), BODY_LIMIT)
        .await
        .unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains(zuse_protocol::cloud_catalog::INFERENCE_PAYMENT_REQUIRED));
    assert!(!text.contains("card"));
    // Released like any other rejection: nothing was generated or charged.
    assert_eq!(*ledger.outcomes.lock().unwrap(), vec![None]);
    task.abort();
}
#[test]
fn only_refusals_that_admitted_nothing_are_rejections() {
    assert_eq!(
        super::rejection_code(402, ""),
        Some(zuse_protocol::cloud_catalog::INFERENCE_PAYMENT_REQUIRED)
    );
    // Room comes back within a minute or so; a day's quota does not.
    for status in [429, 503, 529] {
        assert_eq!(
            super::rejection_code(status, "rate_limited"),
            Some("inference_upstream_busy")
        );
    }
    assert_eq!(
        super::rejection_code(429, "service_quota_exceeded"),
        Some("inference_upstream_quota")
    );
    assert_eq!(
        super::rejection_code(404, "model_at_capacity"),
        Some("inference_upstream_rejected")
    );
    for status in [500, 502, 504] {
        assert_eq!(super::rejection_code(status, ""), None);
    }
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn plan_periods_decide_credits_whatever_the_offer() {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").expect("isolated PostgreSQL required");
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("localhost" | "127.0.0.1" | "::1")
    ));
    let admin = sqlx::PgPool::connect(&url).await.unwrap();
    let schema = format!("paid_plans_{}", uuid::Uuid::new_v4().simple());
    sqlx::raw_sql(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let mut scoped = reqwest::Url::parse(&url).unwrap();
    scoped
        .query_pairs_mut()
        .append_pair("options", &format!("-csearch_path={schema}"));
    let pool = sqlx::PgPool::connect(scoped.as_str()).await.unwrap();
    subscription_fixture(&pool).await;
    let now = 1_000_000;
    // (owner, entitlement provider, offer, period provider, period status, plan, catalog, admits)
    let cases = [
        // A subscriber who bought the original offer, on a Cloud plan period.
        (
            "original-offer",
            "stripe",
            "cloud-workspace-standard-v1",
            "stripe",
            "active",
            "cloud",
            "machine-minutes-v1",
            true,
        ),
        // A comp: manual entitlement and manual period sharing one id.
        (
            "comp",
            "manual",
            "cloud-pro-v1",
            "manual",
            "manual",
            "cloud-max",
            "machine-minutes-v1",
            true,
        ),
        // A comp whose period still says another provider misses the join.
        (
            "comp-mismatch",
            "manual",
            "cloud-starter-v1",
            "polar",
            "manual",
            "cloud",
            "machine-minutes-v1",
            false,
        ),
        // A period with no known plan carries no plan allowance.
        (
            "unknown-plan",
            "stripe",
            "cloud-workspace-standard-v1",
            "stripe",
            "active",
            "legacy",
            "machine-minutes-v1",
            false,
        ),
        // The $1 first week is a plan too.
        (
            "trial",
            "stripe",
            "cloud-starter-v1",
            "stripe",
            "active",
            "cloud-trial",
            "machine-minutes-v1",
            true,
        ),
    ];
    for (owner, provider, offer, billing, status, plan, catalog, _) in cases {
        sqlx::query(
            "INSERT INTO api_entitlements VALUES($1,'cloud-workspace',$2,$3,$1,'active',$4,$5)",
        )
        .bind(owner)
        .bind(offer)
        .bind(provider)
        .bind(now - 1_000)
        .bind(now + 3_600_000)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO api_cloud_billing_periods VALUES($1,$1,$2,$3,$4,$5,$6,$7)")
            .bind(owner)
            .bind(billing)
            .bind(plan)
            .bind(now - 1_000)
            .bind(now + 3_600_000)
            .bind(status)
            .bind(catalog)
            .execute(&pool)
            .await
            .unwrap();
    }
    let mut db = pool.acquire().await.unwrap();
    for (owner, .., admits) in cases {
        assert_eq!(
            credit_eligible(&mut db, owner, now).await.unwrap(),
            admits,
            "{owner}"
        );
    }
    drop(db);
    pool.close().await;
    sqlx::raw_sql(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
}

/// Covers `fixture/model` and the plan-only `fixture/plan-only` for
/// `plan-account` only, like an account with the unlimited add-on; every
/// other owner or model runs on credits. `plan-down`'s plan fails, like the
/// plan's API being unreachable.
const PLAN_COVERED: [&str; 2] = ["fixture/model", "fixture/plan-only"];
struct FixturePlan {
    endpoint: String,
}
#[async_trait::async_trait]
impl PlanUpstream for FixturePlan {
    async fn covered(
        &self,
        owner: &str,
        models: &[&str],
    ) -> Result<std::collections::BTreeSet<String>, ApiError> {
        if owner == "plan-down" {
            return Err(ApiError::unavailable("boundless_unavailable"));
        }
        Ok(models
            .iter()
            .filter(|model| owner == "plan-account" && PLAN_COVERED.contains(*model))
            .map(|model| (*model).to_owned())
            .collect())
    }
    async fn credential(
        &self,
        owner: &str,
        model: &str,
    ) -> Result<Option<PlanCredential>, ApiError> {
        if owner == "plan-down" {
            return Err(ApiError::unavailable("boundless_unavailable"));
        }
        Ok(
            (owner == "plan-account" && PLAN_COVERED.contains(&model)).then(|| PlanCredential {
                key: Zeroizing::new("plan-key".into()),
                endpoint: self.endpoint.clone(),
                model: "maker/fixture-model".into(),
            }),
        )
    }
}

#[tokio::test]
async fn plan_covered_models_run_on_the_plan_uncharged_and_the_rest_on_credits() {
    let seen = Arc::new(Mutex::new(Vec::<(String, String, String)>::new()));
    let router = {
        let seen = seen.clone();
        Router::new().route(
            "/{upstream}/responses",
            post(
                move |axum::extract::Path(upstream): axum::extract::Path<String>,
                      headers: HeaderMap,
                      body: String| {
                    let seen = seen.clone();
                    async move {
                        let auth = headers["authorization"].to_str().unwrap().to_owned();
                        let body: Value = serde_json::from_str(&body).unwrap();
                        let model = body["model"].as_str().unwrap().to_owned();
                        seen.lock().unwrap().push((upstream, auth, model));
                        (
                            StatusCode::OK,
                            [("content-type", "text/event-stream")],
                            SUCCESS,
                        )
                    }
                },
            ),
        )
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let mut inference = Inference::new(
        "fixture-key".into(),
        vec![Model {
            upstream: Some("credits-maker/fixture-model".into()),
            ..model()
        }],
        None,
    )
    .unwrap();
    inference.endpoint = format!("http://{address}/credits/responses");
    let inference = Arc::new(inference.with_plan(Arc::new(FixturePlan {
        endpoint: format!("http://{address}/plan/responses"),
    })));
    let ledger = Arc::new(FakeLedger::default());
    for (owner, id) in [
        ("plan-account", "one"),
        ("credit-account", "two"),
        ("plan-down", "three"),
    ] {
        let response = inference
            .clone()
            .execute(
                ledger.clone(),
                owner.into(),
                id.into(),
                "chat".into(),
                body(),
                None,
            )
            .await
            .unwrap();
        axum::body::to_bytes(response.into_body(), BODY_LIMIT)
            .await
            .unwrap();
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        *seen.lock().unwrap(),
        vec![
            // The plan gets its own id for the model.
            (
                "plan".into(),
                "Bearer plan-key".into(),
                "maker/fixture-model".into()
            ),
            (
                "credits".into(),
                "Bearer fixture-key".into(),
                "credits-maker/fixture-model".into()
            ),
            // A plan that fails never strands the turn: it runs on credits.
            (
                "credits".into(),
                "Bearer fixture-key".into(),
                "credits-maker/fixture-model".into()
            ),
        ]
    );
    assert_eq!(*ledger.plans.lock().unwrap(), vec![true, false, false]);
    // The plan request records usage at no charge; credits pay the price.
    assert_eq!(
        *ledger.outcomes.lock().unwrap(),
        vec![Some(0), Some(20), Some(20)]
    );
    let unlimited = inference.covered("plan-account").await.models;
    assert_eq!(
        unlimited.into_iter().collect::<Vec<_>>(),
        vec!["fixture/model"]
    );
    assert!(inference.covered("credit-account").await.models.is_empty());
    task.abort();
}

/// Parse SSE `data:` payloads from a wire stream and verify the concatenated
/// `response.output_text.delta` text matches `response.completed` `output_text`
/// (the same invariant `zuse_harness::transport::stream` enforces).
fn parse_sse_events(wire: &[u8]) -> Vec<Value> {
    std::str::from_utf8(wire)
        .unwrap()
        .split("\n\n")
        .filter_map(|block| {
            let data = block
                .lines()
                .filter_map(|line| line.strip_prefix("data:").map(str::trim_start))
                .collect::<Vec<_>>()
                .join("\n");
            (!data.is_empty() && data != "[DONE]").then(|| serde_json::from_str(&data).unwrap())
        })
        .collect()
}

#[test]
fn plan_stream_reconciles_dropped_leading_delta_and_unstreamed_suffix() {
    // 1. Upstream drops a leading token ("Funny ") from deltas, but includes it in
    //    both `response.output_item.done` and `response.completed`.
    let dropped_prefix = concat!(
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"coincidence: \"}\n\n",
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"Zuse itself.\"}\n\n",
        "event: response.output_item.done\n",
        "data: {\"type\":\"response.output_item.done\",\"output_index\":0,\"item\":{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Funny coincidence: Zuse itself.\"}]}}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Funny coincidence: Zuse itself.\"}]}],\"usage\":{\"input_tokens\":10,\"output_tokens\":5}}}\n\n",
        "data: trailing-after-terminal\n\n",
    );
    let mut accounting = stream::Accounting::default();
    let mut wire = Vec::new();
    // Feed in small chunks to exercise split-frame buffering.
    for part in dropped_prefix.as_bytes().chunks(17) {
        let out = accounting.push(part).unwrap();
        wire.extend_from_slice(&out);
        if accounting.terminal {
            break;
        }
    }
    assert!(accounting.terminal);
    assert_eq!(accounting.usage, Some(tokens(10, 5)));
    let events = parse_sse_events(&wire);
    let deltas: String = events
        .iter()
        .filter(|e| e["type"] == "response.output_text.delta")
        .filter_map(|e| e["delta"].as_str())
        .collect();
    assert_eq!(deltas, "coincidence: Zuse itself.");
    let item_done = events
        .iter()
        .find(|e| e["type"] == "response.output_item.done")
        .unwrap();
    assert_eq!(
        item_done["item"]["content"][0]["text"],
        "coincidence: Zuse itself."
    );
    let completed = events
        .iter()
        .find(|e| e["type"] == "response.completed")
        .unwrap();
    assert_eq!(
        completed["response"]["output"][0]["content"][0]["text"],
        "coincidence: Zuse itself."
    );
    assert_eq!(completed["response"]["usage"]["output_tokens"], 5);

    // 2. Upstream omits trailing text from deltas, only putting it in `response.completed`.
    let missing_suffix = concat!(
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"Hello\"}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Hello world!\"}]}],\"usage\":{\"input_tokens\":4,\"output_tokens\":2}}}\n\n",
    );
    let mut accounting = stream::Accounting::default();
    let out = accounting.push(missing_suffix.as_bytes()).unwrap();
    assert!(accounting.terminal);
    assert_eq!(accounting.usage, Some(tokens(4, 2)));
    let events = parse_sse_events(&out);
    let deltas: String = events
        .iter()
        .filter(|e| e["type"] == "response.output_text.delta")
        .filter_map(|e| e["delta"].as_str())
        .collect();
    assert_eq!(deltas, "Hello world!");
    let completed = events
        .iter()
        .find(|e| e["type"] == "response.completed")
        .unwrap();
    assert_eq!(
        completed["response"]["output"][0]["content"][0]["text"],
        "Hello world!"
    );
}

#[tokio::test]
async fn a_mismatched_reply_is_reconciled_on_the_plan_and_on_credits() {
    let mismatched = concat!(
        "event: response.output_text.delta\n",
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"coincidence\"}\n\n",
        "event: response.completed\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Funny coincidence\"}]}],\"usage\":{\"input_tokens\":10,\"output_tokens\":5}}}\n\n",
    );
    let router = Router::new().route(
        "/{upstream}/responses",
        post(move || async move {
            (
                StatusCode::OK,
                [("content-type", "text/event-stream")],
                mismatched,
            )
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let mut inference = Inference::new("fixture-key".into(), vec![model()], None).unwrap();
    inference.endpoint = format!("http://{address}/credits/responses");
    let inference = Arc::new(inference.with_plan(Arc::new(FixturePlan {
        endpoint: format!("http://{address}/plan/responses"),
    })));
    let ledger = Arc::new(FakeLedger::default());

    let plan_response = inference
        .clone()
        .execute(
            ledger.clone(),
            "plan-account".into(),
            "plan-1".into(),
            "chat".into(),
            body(),
            None,
        )
        .await
        .unwrap();
    let plan_wire = axum::body::to_bytes(plan_response.into_body(), BODY_LIMIT)
        .await
        .unwrap();
    let plan_events = parse_sse_events(&plan_wire);
    let plan_completed = plan_events
        .iter()
        .find(|e| e["type"] == "response.completed")
        .unwrap();
    assert_eq!(
        plan_completed["response"]["output"][0]["content"][0]["text"],
        "coincidence"
    );

    let credit_response = inference
        .execute(
            ledger,
            "credit-account".into(),
            "credit-1".into(),
            "chat".into(),
            body(),
            None,
        )
        .await
        .unwrap();
    let credit_wire = axum::body::to_bytes(credit_response.into_body(), BODY_LIMIT)
        .await
        .unwrap();
    let credit_events = parse_sse_events(&credit_wire);
    let credit_completed = credit_events
        .iter()
        .find(|e| e["type"] == "response.completed")
        .unwrap();
    assert_eq!(
        credit_completed["response"]["output"][0]["content"][0]["text"],
        "coincidence"
    );

    task.abort();
}

/// A plan upstream at `http://{address}/{upstream}/responses` that records
/// every request it receives, for the placement tests below.
async fn recording_upstream() -> (
    std::net::SocketAddr,
    Arc<Mutex<Vec<(String, String)>>>,
    tokio::task::JoinHandle<()>,
) {
    let seen = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
    let router = {
        let seen = seen.clone();
        Router::new().route(
            "/{upstream}/responses",
            post(
                move |axum::extract::Path(upstream): axum::extract::Path<String>, body: String| {
                    let seen = seen.clone();
                    async move {
                        let body: Value = serde_json::from_str(&body).unwrap();
                        let model = body["model"].as_str().unwrap().to_owned();
                        seen.lock().unwrap().push((upstream, model));
                        (
                            StatusCode::OK,
                            [("content-type", "text/event-stream")],
                            SUCCESS,
                        )
                    }
                },
            ),
        )
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    (address, seen, task)
}

#[tokio::test]
async fn local_requests_run_only_on_the_plan_and_never_on_credits() {
    let (address, seen, task) = recording_upstream().await;
    let mut inference = Inference::new("fixture-key".into(), vec![model()], None).unwrap();
    inference.endpoint = format!("http://{address}/credits/responses");
    let inference = Arc::new(inference.with_plan(Arc::new(FixturePlan {
        endpoint: format!("http://{address}/plan/responses"),
    })));
    let ledger = Arc::new(FakeLedger::default());
    // The add-on covers the model: it runs on the plan, uncharged.
    let response = inference
        .clone()
        .execute_local(
            ledger.clone(),
            "plan-account".into(),
            "one".into(),
            "chat".into(),
            body(),
        )
        .await
        .unwrap();
    axum::body::to_bytes(response.into_body(), BODY_LIMIT)
        .await
        .unwrap();
    // No add-on: a credit model from the user's own computer is refused
    // before anything is held or sent upstream, whatever app asks.
    let refused = inference
        .clone()
        .execute_local(
            ledger.clone(),
            "credit-account".into(),
            "two".into(),
            "chat".into(),
            body(),
        )
        .await
        .unwrap_err();
    assert_eq!(refused.code, CLOUD_ONLY);
    // The plan is down: a cloud computer would fall back to credits, the
    // user's own computer fails instead of spending them.
    let down = inference
        .clone()
        .execute_local(
            ledger.clone(),
            "plan-down".into(),
            "three".into(),
            "chat".into(),
            body(),
        )
        .await
        .unwrap_err();
    assert_eq!(down.code, PLAN_UNAVAILABLE);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        *seen.lock().unwrap(),
        vec![("plan".into(), "maker/fixture-model".into())]
    );
    assert_eq!(*ledger.plans.lock().unwrap(), vec![true]);
    assert_eq!(*ledger.outcomes.lock().unwrap(), vec![Some(0)]);
    task.abort();
}

#[tokio::test]
async fn the_local_catalog_lists_only_models_the_add_on_covers() {
    let mut other = model();
    other.id = "other/model".into();
    let inference = Inference::new("fixture-key".into(), vec![model(), other], None)
        .unwrap()
        .with_plan(Arc::new(FixturePlan {
            endpoint: "http://127.0.0.1:9/plan/responses".into(),
        }));
    let ids = |models: Vec<Model>| models.into_iter().map(|m| m.id).collect::<Vec<_>>();
    let plan = inference.covered("plan-account").await;
    assert_eq!(
        ids(inference.local_offer(&plan, &[])),
        vec!["fixture/model"]
    );
    // No add-on: no model at all, never the credit list.
    assert!(
        inference
            .local_offer(&inference.covered("credit-account").await, &[])
            .is_empty()
    );
    // The workspace model policy still narrows it.
    assert!(
        inference
            .local_offer(&plan, &["other/model".into()])
            .is_empty()
    );
    // Without a plan upstream nothing is Unlimited, so nothing is local.
    let credits_only = Inference::new("fixture-key".into(), vec![model()], None).unwrap();
    assert!(
        credits_only
            .local_offer(&credits_only.covered("plan-account").await, &[])
            .is_empty()
    );
}

/// Covers every model for every owner, closed ones included, like a
/// misconfigured allow-list.
struct EverythingPlan {
    endpoint: String,
}
#[async_trait::async_trait]
impl PlanUpstream for EverythingPlan {
    async fn covered(
        &self,
        _: &str,
        models: &[&str],
    ) -> Result<std::collections::BTreeSet<String>, ApiError> {
        Ok(models.iter().map(|model| (*model).to_owned()).collect())
    }
    async fn credential(&self, _: &str, model: &str) -> Result<Option<PlanCredential>, ApiError> {
        Ok(Some(PlanCredential {
            key: Zeroizing::new("plan-key".into()),
            endpoint: self.endpoint.clone(),
            model: model.into(),
        }))
    }
}

#[tokio::test]
async fn closed_models_never_reach_the_plan_from_anywhere() {
    let (address, seen, task) = recording_upstream().await;
    let mut closed = model();
    closed.id = "claude-fixture".into();
    let mut inference = Inference::new("fixture-key".into(), vec![closed], None).unwrap();
    inference.endpoint = format!("http://{address}/credits/responses");
    let inference = Arc::new(inference.with_plan(Arc::new(EverythingPlan {
        endpoint: format!("http://{address}/plan/responses"),
    })));
    let mut request = body();
    request["model"] = json!("claude-fixture");
    let ledger = Arc::new(FakeLedger::default());
    // A cloud computer runs it on credits, never on the plan.
    let response = inference
        .clone()
        .execute(
            ledger.clone(),
            "plan-account".into(),
            "one".into(),
            "chat".into(),
            request.clone(),
            None,
        )
        .await
        .unwrap();
    axum::body::to_bytes(response.into_body(), BODY_LIMIT)
        .await
        .unwrap();
    // The user's own computer is refused: it is a credit model there.
    let refused = inference
        .clone()
        .execute_local(
            ledger.clone(),
            "plan-account".into(),
            "two".into(),
            "chat".into(),
            request,
        )
        .await
        .unwrap_err();
    assert_eq!(refused.code, CLOUD_ONLY);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        *seen.lock().unwrap(),
        vec![("credits".into(), "claude-fixture".into())]
    );
    // Nor is it ever marked Unlimited, so no picker lists it locally.
    let plan = inference.covered("plan-account").await;
    assert!(plan.models.is_empty());
    assert!(inference.local_offer(&plan, &[]).is_empty());
    task.abort();
}

#[tokio::test]
async fn a_member_session_never_reaches_the_cloud_computer_inference_route() {
    // Older apps never call the local route; a member session sent to the
    // cloud computer route (any app version) is refused before anything.
    let mut headers = HeaderMap::new();
    headers.insert("authorization", "Bearer member-session".parse().unwrap());
    let Err(refused) = principal(None, &headers, Some("computer")).await else {
        panic!("a member session reached the cloud computer route");
    };
    assert_eq!(refused.code, "managed_inference_cloud_computer_required");
}

#[test]
fn plan_only_defaults_off_and_round_trips() {
    let models: Vec<Model> = serde_json::from_value(json!([
        {"id":"a","label":"A","contextWindowTokens":10,"maxOutputTokens":5,"inputMicrosPerMillion":1,"outputMicrosPerMillion":1,"priceVersion":"v1"},
        {"id":"b","label":"B","contextWindowTokens":10,"maxOutputTokens":5,"inputMicrosPerMillion":1,"outputMicrosPerMillion":1,"priceVersion":"v1","planOnly":true}
    ]))
    .unwrap();
    assert!(!models[0].plan_only && models[1].plan_only);
    // Only a plan-only model carries the field, so model lists stay as before.
    assert!(
        serde_json::to_value(&models[0])
            .unwrap()
            .get("planOnly")
            .is_none()
    );
    assert_eq!(serde_json::to_value(&models[1]).unwrap()["planOnly"], true);
}

#[tokio::test]
async fn plan_only_models_are_offered_and_run_only_on_a_covering_plan() {
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let router = {
        let seen = seen.clone();
        Router::new().route(
            "/{upstream}/responses",
            post(
                move |axum::extract::Path(upstream): axum::extract::Path<String>| {
                    let seen = seen.clone();
                    async move {
                        seen.lock().unwrap().push(upstream);
                        (
                            StatusCode::OK,
                            [("content-type", "text/event-stream")],
                            SUCCESS,
                        )
                    }
                },
            ),
        )
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let plan_only = Model {
        id: "fixture/plan-only".into(),
        plan_only: true,
        ..model()
    };
    let mut inference =
        Inference::new("fixture-key".into(), vec![model(), plan_only], None).unwrap();
    inference.endpoint = format!("http://{address}/credits/responses");
    let inference = Arc::new(inference.with_plan(Arc::new(FixturePlan {
        endpoint: format!("http://{address}/plan/responses"),
    })));
    let offered = |owner: &'static str| {
        let inference = inference.clone();
        async move {
            inference
                .offered(&inference.covered(owner).await, &[], Placement::Cloud)
                .into_iter()
                .map(|(model, unlimited)| (model.id.clone(), unlimited))
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(
        offered("plan-account").await,
        vec![
            ("fixture/model".into(), true),
            ("fixture/plan-only".into(), true)
        ]
    );
    // Without a covering plan the plan-only model is not listed at all.
    assert_eq!(
        offered("credit-account").await,
        vec![("fixture/model".into(), false)]
    );
    // Missing because the plan could not be read is not the same as not
    // offered, and is said.
    for (owner, count, unread) in [
        ("plan-down", 1, true),
        ("credit-account", 1, false),
        ("plan-account", 2, false),
    ] {
        let plan = inference.covered(owner).await;
        let (models, missing) = inference.offered_now(&plan, &[], Placement::Cloud);
        assert_eq!((models.len(), missing), (count, unread), "{owner}");
    }
    // The workspace model policy still narrows a covering plan's list.
    assert_eq!(
        inference
            .offered(
                &inference.covered("plan-account").await,
                &["managed/fixture/model".into()],
                Placement::Cloud
            )
            .into_iter()
            .map(|(model, _)| model.id.as_str())
            .collect::<Vec<_>>(),
        vec!["fixture/model"]
    );
    // The same rule on the user's own computer: only what the plan covers.
    let local = |owner: &'static str| {
        let inference = inference.clone();
        async move {
            inference
                .offered(&inference.covered(owner).await, &[], Placement::Local)
                .into_iter()
                .map(|(model, _)| model.id.clone())
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(
        local("plan-account").await,
        vec!["fixture/model".to_owned(), "fixture/plan-only".to_owned()]
    );
    assert!(local("credit-account").await.is_empty());
    let ledger = Arc::new(FakeLedger::default());
    let mut request = body();
    request["model"] = json!("fixture/plan-only");
    for (owner, id, refused) in [
        ("plan-account", "one", None),
        // No plan, or a plan that is down: never falls back to credits.
        ("credit-account", "two", Some(PLAN_ONLY)),
        ("plan-down", "three", Some(PLAN_UNAVAILABLE)),
    ] {
        let result = inference
            .clone()
            .execute(
                ledger.clone(),
                owner.into(),
                id.into(),
                "chat".into(),
                request.clone(),
                None,
            )
            .await;
        match result {
            Ok(response) if refused.is_none() => {
                axum::body::to_bytes(response.into_body(), BODY_LIMIT)
                    .await
                    .unwrap();
            }
            Err(error) if refused == Some(error.code) => {}
            _ => panic!("{owner}: unexpected outcome"),
        }
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(*seen.lock().unwrap(), vec!["plan".to_owned()]);
    // Refused requests are never admitted, so nothing is held or charged.
    assert_eq!(*ledger.plans.lock().unwrap(), vec![true]);
    task.abort();
}

#[test]
fn only_open_models_of_the_faulty_provider_are_asked_over_chat() {
    let ours = "https://api.staging.inference.boundless.network/v1/responses";
    let chat = |url, model| chat::endpoint(chat::PROVIDER, url, model);
    for model in ["z-ai/glm-5.3-flash", "moonshotai/kimi-k3.1-pro"] {
        assert_eq!(
            chat(ours, model).as_deref(),
            Some("https://api.staging.inference.boundless.network/v1/chat/completions")
        );
    }
    for model in ["openai/gpt-6-luna", "anthropic/claude-haiku-5.5"] {
        assert_eq!(chat(ours, model), None);
    }
    for other in [
        "https://example.test/v1/responses",
        "https://notboundless.network/v1/responses",
        "https://api.boundless.network/v1/messages",
    ] {
        assert_eq!(chat(other, "z-ai/glm-5.3-flash"), None, "{other}");
    }
}

#[test]
fn a_conversation_keeps_its_shape_over_chat() {
    let picture = "data:image/png;base64,AA==";
    let input = vec![
        json!({"role": "user", "content": [{"type": "input_text", "text": "See"}, {"type": "input_image", "image_url": picture}]}),
        json!({"type": "reasoning", "summary": [{"type": "summary_text", "text": "I should look"}]}),
        json!({"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "Looking"}]}),
        json!({"type": "function_call", "call_id": "a", "name": "look", "arguments": "{}"}),
        json!({"type": "function_call", "call_id": "b", "name": "look", "arguments": "{}"}),
        json!({"type": "function_call_output", "call_id": "a", "output": [{"type": "input_text", "text": "a cat"}, {"type": "input_image", "image_url": picture}]}),
        json!({"type": "function_call_output", "call_id": "b", "output": "nothing"}),
        json!({"type": "reasoning", "summary": [{"type": "summary_text", "text": "Alone"}]}),
        json!({"role": "user", "content": [{"type": "input_text", "text": "And now?"}]}),
    ];
    let look = json!({"name": "look", "description": "Look", "parameters": {"type": "object"}, "strict": false});
    let mut tool = look.clone();
    tool["type"] = json!("function");
    let mut sent = chat::request(&json!({
        "model": "maker/open", "stream": true, "store": false, "max_output_tokens": 50,
        "instructions": "Be kind", "user": "owner", "prompt_cache_key": "key",
        "reasoning": {"effort": "high", "summary": "auto"},
        "include": ["reasoning.encrypted_content"],
        "tools": [tool],
        "tool_choice": {"type": "function", "name": "look"},
        "input": input,
    }));
    let image = json!({"type": "image_url", "image_url": {"url": picture}});
    let call = |id: &str| json!({"id": id, "type": "function", "function": {"name": "look", "arguments": "{}"}});
    let messages = vec![
        json!({"role": "system", "content": "Be kind"}),
        json!({"role": "user", "content": [{"type": "text", "text": "See"}, image]}),
        json!({"role": "assistant", "content": "Looking", "reasoning_content": "I should look", "tool_calls": [call("a"), call("b")]}),
        json!({"role": "tool", "tool_call_id": "a", "content": "a cat"}),
        json!({"role": "tool", "tool_call_id": "b", "content": "nothing"}),
        json!({"role": "user", "content": [image]}),
        json!({"role": "user", "content": "And now?"}),
    ];
    assert_eq!(sent["messages"].take(), json!(messages));
    assert_eq!(
        sent,
        json!({
            "model": "maker/open", "messages": null, "stream": true,
            "stream_options": {"include_usage": true}, "max_tokens": 50,
            "user": "owner", "prompt_cache_key": "key", "reasoning_effort": "high",
            "tools": [{"type": "function", "function": look}],
            "tool_choice": {"type": "function", "function": {"name": "look"}},
        })
    );
}

/// Chat pieces as the provider sent them on 2026-12-28. The third one ends the
/// thinking and starts the answer: its words are what `/responses` loses.
const CHAT: &str = concat!(
    "data: {\"id\":\"chatcmpl-1\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"\"}}]}\n\n",
    ": keepalive\n\n",
    "data: {\"id\":\"chatcmpl-1\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"Greet\"}}]}\n\n",
    "data: {\"id\":\"chatcmpl-1\",\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\" them.\",\"content\":\"Hello\"}}]}\n\n",
    "data: {\"id\":\"chatcmpl-1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\" there! 👋\"}}]}\n\n",
    "data: {\"id\":\"chatcmpl-1\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"id\":\"call_1\",\"function\":{\"arguments\":\"\",\"name\":\"read_file\"},\"type\":\"function\",\"index\":0}]}}]}\n\n",
    "data: {\"id\":\"chatcmpl-1\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"function\":{\"arguments\":\"{\\\"path\\\":\"},\"index\":0}]}}]}\n\n",
    "data: {\"id\":\"chatcmpl-1\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"function\":{\"arguments\":\"\\\"README.md\\\"}\"},\"index\":0}]}}]}\n\n",
    "data: {\"id\":\"chatcmpl-1\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
    "data: {\"id\":\"chatcmpl-1\",\"choices\":[],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":5,\"completion_tokens_details\":{\"reasoning_tokens\":2},\"prompt_tokens_details\":{\"cached_tokens\":4,\"cache_write_tokens\":0}}}\n\n",
    "data: [DONE]\n\n",
);

#[tokio::test]
async fn a_reply_over_chat_keeps_its_first_words_and_is_charged_once() {
    let seen = Arc::new(Mutex::new(Vec::<Value>::new()));
    let captured = seen.clone();
    let router = Router::new().route(
        "/v1/chat/completions",
        post(move |Json(value): Json<Value>| {
            let captured = captured.clone();
            async move {
                captured.lock().unwrap().push(value);
                (
                    StatusCode::OK,
                    [("content-type", "text/event-stream")],
                    CHAT,
                )
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let mut inference = Inference::new("fixture-key".into(), vec![model()], None).unwrap();
    inference.endpoint = format!("http://{address}/v1/responses");
    inference.chat_provider = "127.0.0.1";
    let ledger = Arc::new(FakeLedger::default());
    let response = Arc::new(inference)
        .execute(
            ledger.clone(),
            "account".into(),
            "one".into(),
            "chat".into(),
            body(),
            None,
        )
        .await
        .unwrap();
    let wire = axum::body::to_bytes(response.into_body(), BODY_LIMIT)
        .await
        .unwrap();
    let events = parse_sse_events(&wire);
    let pieces = |kind: &str| -> String {
        events
            .iter()
            .filter(|e| e["type"] == kind)
            .filter_map(|e| e["delta"].as_str())
            .collect()
    };
    assert_eq!(pieces("response.output_text.delta"), "Hello there! 👋");
    assert_eq!(
        pieces("response.reasoning_summary_text.delta"),
        "Greet them."
    );
    assert_eq!(
        pieces("response.function_call_arguments.delta"),
        "{\"path\":\"README.md\"}"
    );
    let last = events.last().unwrap();
    assert_eq!(last["type"], "response.completed");
    let output = last["response"]["output"].as_array().unwrap();
    assert_eq!(output.len(), 3);
    assert_eq!(output[0]["summary"][0]["text"], "Greet them.");
    assert_eq!(output[1]["content"][0]["text"], "Hello there! 👋");
    assert_eq!(output[2]["call_id"], "call_1");
    assert_eq!(output[2]["name"], "read_file");
    assert_eq!(output[2]["arguments"], "{\"path\":\"README.md\"}");
    let usage = &last["response"]["usage"];
    assert_eq!(usage["input_tokens_details"]["cached_tokens"], 4);
    assert_eq!(usage["output_tokens_details"]["reasoning_tokens"], 2);
    assert_eq!(seen.lock().unwrap().len(), 1);
    assert_eq!(seen.lock().unwrap()[0]["messages"][0]["role"], "user");
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(*ledger.outcomes.lock().unwrap(), vec![Some(20)]);
    task.abort();
}

#[test]
fn a_chat_reply_ends_the_same_way_for_every_chunk_layout() {
    let read = |wire: &str, size: usize| {
        let mut reply = chat::Reply::default();
        let mut accounting = stream::Accounting::default();
        let mut out = Vec::new();
        for part in wire.as_bytes().chunks(size) {
            out.extend(accounting.push(&reply.push(part).unwrap()).unwrap());
        }
        (
            parse_sse_events(&out),
            accounting.terminal,
            accounting.usage,
        )
    };
    let used = Tokens {
        cached: 4,
        ..tokens(10, 5)
    };
    for size in [1, 7, 4096] {
        let (events, terminal, usage) = read(CHAT, size);
        assert!(terminal);
        assert_eq!(usage, Some(used));
        assert_eq!(
            events
                .iter()
                .filter(|e| e["response"]["output"].is_array())
                .count(),
            1
        );
    }
    // Stopped at the limit: incomplete, and still charged.
    let (events, terminal, usage) = read(&CHAT.replace("\"tool_calls\"}]", "\"length\"}]"), 64);
    assert!(terminal);
    assert_eq!(usage, Some(used));
    let last = events.last().unwrap();
    assert_eq!(last["type"], "response.incomplete");
    assert_eq!(
        last["response"]["incomplete_details"]["reason"],
        "max_output_tokens"
    );
    // Cut off before the provider said why it stopped: no ending is made up.
    let cut = &CHAT[..CHAT.find("\"finish_reason\"").unwrap()];
    assert!(!read(cut, 64).1);
    // An error keeps its code and none of the provider's words.
    let (events, terminal, _) = read(
        "data: {\"error\":{\"code\":\"rate_limit_exceeded\",\"message\":\"private\"}}\n\n",
        64,
    );
    assert!(!terminal);
    assert_eq!(
        events,
        vec![json!({"type": "error", "error": {"code": "rate_limit_exceeded"}})]
    );
}
