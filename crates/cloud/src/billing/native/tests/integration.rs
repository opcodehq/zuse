use super::*;
use axum::{
    Json, Router,
    extract::{Form, Path, State},
    http::HeaderMap,
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use sqlx::postgres::PgPoolOptions;
use std::{
    collections::HashMap,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering},
    },
};

struct WalletClock(AtomicI64);
impl brokeboy::storage::Clock for WalletClock {
    fn now(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

#[derive(Default)]
struct Processor {
    sessions: Mutex<HashMap<String, Value>>,
    checkout_posts: AtomicUsize,
    subscription: Mutex<Value>,
    paid: AtomicBool,
}
async fn create_customer(
    headers: HeaderMap,
    Form(form): Form<HashMap<String, String>>,
) -> Json<Value> {
    assert_eq!(headers["authorization"], "Bearer sk_test_fixture");
    let id = if form["metadata[brokeboy_customer]"] == "organization:policy" {
        "cus_policy"
    } else {
        "cus_native"
    };
    Json(
        json!({"id":id,"livemode":false,"metadata":{"brokeboy_customer":form["metadata[brokeboy_customer]"],"brokeboy_environment":"test"}}),
    )
}
async fn customer() -> Json<Value> {
    Json(
        json!({"id":"cus_native","livemode":false,"metadata":{"brokeboy_customer":"user-native","brokeboy_environment":"test"}}),
    )
}
async fn checkout(
    State(p): State<Arc<Processor>>,
    Form(form): Form<HashMap<String, String>>,
) -> Json<Value> {
    assert_eq!(form["customer"], "cus_native");
    let id = if form["mode"] == "payment" {
        "cs_credit"
    } else {
        "cs_cloud"
    };
    let mut metadata = serde_json::Map::new();
    for (key, value) in &form {
        if let Some(name) = key
            .strip_prefix("metadata[")
            .and_then(|k| k.strip_suffix(']'))
        {
            metadata.insert(name.into(), json!(value));
        }
    }
    let amount = form
        .get("line_items[0][price_data][unit_amount]")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(4000);
    let value = json!({"id":id,"livemode":false,"mode":form["mode"],"customer":"cus_native","currency":"usd","amount_total":amount,"payment_status":"paid","subscription":if id=="cs_cloud"{json!("sub_native")}else{Value::Null},"metadata":metadata,"payment_intent":{"status":"succeeded","amount_received":amount,"latest_charge":{"paid":true,"captured":true,"amount_captured":amount,"currency":"usd"}}});
    p.sessions.lock().unwrap().insert(id.into(), value);
    p.checkout_posts.fetch_add(1, Ordering::SeqCst);
    Json(json!({"id":id,"url":format!("https://checkout.stripe.com/{id}")}))
}
async fn session(State(p): State<Arc<Processor>>, Path(id): Path<String>) -> Json<Value> {
    let mut value = p.sessions.lock().unwrap()[&id].clone();
    if !p.paid.load(Ordering::SeqCst) {
        value["payment_status"] = json!("unpaid");
    }
    Json(value)
}
async fn subscription(State(p): State<Arc<Processor>>) -> Json<Value> {
    Json(p.subscription.lock().unwrap().clone())
}
async fn price() -> Json<Value> {
    Json(
        json!({"id":"price_native","livemode":false,"active":true,"currency":"usd","unit_amount":2000,"recurring":{"interval":"month"}}),
    )
}
async fn portal() -> Json<Value> {
    Json(json!({"url":"https://billing.stripe.com/native"}))
}
pub(super) fn signed(event: &Value) -> (HeaderMap, Vec<u8>) {
    let bytes = serde_json::to_vec(event).unwrap();
    let ts = chrono::Utc::now().timestamp();
    let mut mac = Hmac::<Sha256>::new_from_slice(b"whsec_fixture").unwrap();
    mac.update(format!("{ts}.").as_bytes());
    mac.update(&bytes);
    let signature = mac
        .finalize()
        .into_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let mut h = HeaderMap::new();
    h.insert(
        "stripe-signature",
        format!("t={ts},v1={signature}").parse().unwrap(),
    );
    (h, bytes)
}
pub(super) fn signer() -> crate::tickets::TicketSigner {
    let signing = ed25519_dalek::SigningKey::from_bytes(&[19; 32]);
    crate::tickets::TicketSigner::from_jwk(&json!({"kty":"OKP","crv":"Ed25519","d":URL_SAFE_NO_PAD.encode([19;32]),"x":URL_SAFE_NO_PAD.encode(signing.verifying_key().as_bytes())}).to_string(),"https://api.example.test").unwrap()
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn native_commerce_webhooks_machine_minutes_and_recovery() {
    use zuse_protocol::cloud_billing::plans::CLOUD_OFFER as CLOUD_PLAN;
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL")
        .expect("isolated localhost PostgreSQL required");
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("127.0.0.1" | "localhost" | "::1")
    ));
    let admin = PgPool::connect(&url).await.unwrap();
    let schema = format!("native_billing_{}", uuid::Uuid::new_v4().simple());
    sqlx::raw_sql(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let mut scoped_url = reqwest::Url::parse(&url).unwrap();
    scoped_url
        .query_pairs_mut()
        .append_pair("options", &format!("-csearch_path={schema}"));
    let pool = PgPoolOptions::new()
        .max_connections(8)
        .connect(scoped_url.as_str())
        .await
        .unwrap();
    let wakeups = include_str!("../../../../migrations/0043_work_wakeups.sql");
    let notify = &wakeups[..wakeups.find("END $body$;").unwrap() + "END $body$;".len()];
    for sql in [
        include_str!("../../../../migrations/0000_application.sql"),
        include_str!("../../../../migrations/0001_control_plane.sql"),
        notify,
        include_str!("../../../../migrations/0054_machine_minute_plans.sql"),
        MIGRATION,
        crate::inference::MIGRATION,
    ] {
        sqlx::raw_sql(sql).execute(&pool).await.unwrap();
    }
    sqlx::raw_sql(
        "INSERT INTO zuse_rust_control_owners VALUES('billing','user-native','rust',1,0)",
    )
    .execute(&pool)
    .await
    .unwrap();
    let processor = Arc::new(Processor::default());
    processor.paid.store(true, Ordering::SeqCst);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(
        axum::serve(
            listener,
            Router::new()
                .route("/customers", post(create_customer))
                .route("/customers/cus_native", get(customer))
                .route("/prices/price_native", get(price))
                .route("/checkout/sessions", post(checkout))
                .route("/checkout/sessions/{id}", get(session))
                .route("/subscriptions/sub_native", get(subscription))
                .route("/billing_portal/sessions", post(portal))
                .with_state(processor.clone()),
        )
        .into_future(),
    );
    let mut options =
        brokeboy::stripe::StripeOptions::new("sk_test_fixture".into(), "whsec_fixture".into());
    options.api_base = base;
    let adapter: Arc<dyn PaymentProvider> =
        Arc::new(brokeboy::stripe::Stripe::new(options).unwrap());
    let provider: Arc<dyn PaymentProvider> =
        Arc::new(Providers::new("stripe".into(), vec![adapter]).unwrap());
    let clock = Arc::new(WalletClock(AtomicI64::new(
        chrono::Utc::now().timestamp_millis(),
    )));
    let engine = Billing::open(
        DatabaseConnection {
            driver: Dialect::Postgres,
            url: scoped_url.to_string(),
            max_connections: Some(4),
            acquire_timeout_ms: Some(3000),
        },
        BillingOptions {
            clock: clock.clone(),
            provider: Some(provider.clone()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let native = NativeBilling {
        engine: engine.clone().into(),
        environment: Environment::Test,
        provider,
        accounts: HashSet::from(["user-native".into(), "organization:policy".into()]),
        default_provider: "stripe".into(),
        return_origin: "https://api.example.test".into(),
        automatic_tax: false,
        signer: Some(signer()),
        portal_configuration: None,
    };
    let control = BillingControl::from_pool(
        pool.clone(),
        vec!["user-native".into(), "organization:policy".into()],
    )
    .with_native_billing(native);
    control.publish_native_catalog(json!({"features":[{"id":CREDIT_WALLET,"kind":"consumable"}],"plans":[{"id":CLOUD_PLAN,"name":"Cloud","kind":"subscription","currency":"usd","amount":"20","interval":"month","stripePriceId":"price_native","items":[]}]}),0).await.unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    control
        .enroll_native("user-native", false, now)
        .await
        .unwrap();
    assert!(control.native_for("other-user").await.unwrap().is_none());
    let first = control
        .native_checkout("user-native", CLOUD_PLAN, now, Some("request-1"))
        .await
        .unwrap();
    let replay = control
        .native_checkout("user-native", CLOUD_PLAN, now + 5000, Some("request-1"))
        .await
        .unwrap();
    assert_eq!(first, replay);
    assert_eq!(processor.checkout_posts.load(Ordering::SeqCst), 1);
    assert_eq!(
        control.native_portal("user-native").await.unwrap().unwrap(),
        "https://billing.stripe.com/native"
    );
    assert_eq!(
        control
            .native_balance("user-native")
            .await
            .unwrap()
            .unwrap()
            .credit_cents,
        0,
        "plans grant machine minutes, never prepaid credits"
    );
    assert!(
        control
            .native_receipt("other-user", "payment:request-1")
            .await
            .is_none()
    );

    // A real signed notification is accepted durably, then canonical provider state
    // provisions the host's access/period projection through the maintenance worker.
    let start = (now / 1000) - 60;
    let end = start + 2_592_000;
    *processor.subscription.lock().unwrap() = json!({"id":"sub_native","customer":"cus_native","livemode":false,"status":"active","latest_invoice":{"status":"paid"},"metadata":{"brokeboy_customer":"user-native","brokeboy_environment":"test","brokeboy_plan":CLOUD_PLAN},"cancel_at_period_end":false,"items":{"data":[{"id":"si_native","quantity":1,"current_period_start":start,"current_period_end":end,"price":{"id":"price_native","recurring":{"usage_type":"licensed"},"metadata":{"brokeboy_plan":CLOUD_PLAN}}}]}});
    let event = json!({"id":"evt_native_subscription","type":"customer.subscription.updated","livemode":false,"data":{"object":{"id":"sub_native","customer":"cus_native","metadata":{"brokeboy_customer":"user-native","brokeboy_environment":"test"}}}});
    let (headers, bytes) = signed(&event);
    assert!(
        control
            .native_webhook(Some("polar"), &headers, &bytes)
            .await
            .is_err()
    );
    assert!(
        control
            .native_webhook(Some("stripe"), &HeaderMap::new(), &bytes)
            .await
            .is_err()
    );
    // The API process projects an accepted notification itself, right after it
    // commits, without waiting for the billing worker; replays coalesce into
    // one follow-up task per account, which ends once nothing is due soon.
    let serving = control.clone().with_native_follow_ups();
    let accepted = std::time::Instant::now();
    for _ in 0..2 {
        serving
            .native_webhook(Some("stripe"), &headers, &bytes)
            .await
            .unwrap()
            .unwrap();
    }
    assert!(serving.follow_up_active("user-native"));
    let projected = loop {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM api_entitlements WHERE account_id='user-native' AND status='active'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        if count == 1 {
            break accepted.elapsed();
        }
        assert!(accepted.elapsed() < std::time::Duration::from_secs(10));
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    };
    println!("webhook_to_projection_ms={}", projected.as_millis());
    // The same pass in the billing worker stays idempotent crash recovery.
    control.native_maintenance().await.unwrap();
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM api_entitlements WHERE account_id='user-native' AND status='active'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(count, 1);
    // The projected period is a Cloud machine-minute period. Embedded billing
    // has no metered pay as you go, so it stops at its allowance.
    let store = crate::store::Store::from_pool(pool.clone()).with_billing_control(control.clone());
    let summary = store.billing_summary("user-native", now).await.unwrap();
    let plan = summary.plan.clone().unwrap();
    assert_eq!(
        plan.plan_id,
        zuse_protocol::cloud_billing::plans::PlanId::Cloud
    );
    assert_eq!(plan.included_machine_minutes, 33_600);
    assert_eq!(summary.overage_cap_micros, 0);
    assert_eq!(summary.base_price_micros, 20_000_000);
    let cap = zuse_protocol::cloud_billing::BillingCapRequest {
        overage_cap_micros: 30_000_000,
        idempotency_key: "raise-cap".into(),
    };
    assert_eq!(
        store
            .billing_set_cap("user-native", cap, now)
            .await
            .unwrap_err()
            .code,
        "billing_cap_unavailable"
    );
    // Reprojection keeps the same terms.
    control
        .sync_native_subscriptions("user-native")
        .await
        .unwrap();
    assert_eq!(
        store
            .billing_summary("user-native", now)
            .await
            .unwrap()
            .plan,
        Some(plan)
    );

    control
        .native_prepaid_checkout("user-native", 1000, Some("topup-1"))
        .await
        .unwrap();
    control
        .native_prepaid_checkout("user-native", 1000, Some("topup-1"))
        .await
        .unwrap();
    assert!(
        control
            .native_prepaid_checkout("user-native", 2500, Some("topup-1"))
            .await
            .is_err()
    );
    let prepaid = processor.sessions.lock().unwrap()["cs_credit"].clone();
    let event = json!({"id":"evt_native_prepaid","type":"checkout.session.completed","livemode":false,"data":{"object":prepaid}});
    let (h, b) = signed(&event);
    processor.paid.store(false, Ordering::SeqCst);
    control
        .native_webhook(Some("stripe"), &h, &b)
        .await
        .unwrap();
    control.native_maintenance().await.unwrap();
    assert_eq!(
        control
            .native_balance("user-native")
            .await
            .unwrap()
            .unwrap()
            .credit_cents,
        0
    );
    processor.paid.store(true, Ordering::SeqCst);
    let mut event = event.clone();
    event["id"] = json!("evt_native_prepaid_confirmed");
    event["type"] = json!("checkout.session.async_payment_succeeded");
    let (h, b) = signed(&event);
    control
        .native_webhook(Some("stripe"), &h, &b)
        .await
        .unwrap();
    control.native_maintenance().await.unwrap();
    control
        .native_webhook(Some("stripe"), &h, &b)
        .await
        .unwrap();
    control.native_maintenance().await.unwrap();
    assert_eq!(
        control
            .native_balance("user-native")
            .await
            .unwrap()
            .unwrap()
            .credit_cents,
        1000
    );
    // Wallet expiry must release estimates even when the inference worker never ran.
    // A lost settlement ACK is replayable; an uncommitted late debit is waived.
    let clock_before = clock.0.load(Ordering::SeqCst);
    let balance_before = control
        .native_balance("user-native")
        .await
        .unwrap()
        .unwrap()
        .credit_cents;
    let available_before = engine
        .call(
            "credits.balance",
            json!({"customerId":"user-native","feature":CREDIT_WALLET}),
        )
        .await
        .unwrap()["available"]
        .clone();
    for id in ["inference:missing-final-usage", "inference:late-settlement"] {
        control
            .reserve_hosted_model(
                "user-native",
                &ModelReservation {
                    request_id: id.into(),
                    chat_id: "expiry-chat".into(),
                    model: "fixture".into(),
                    estimate_micros: 500_000,
                    member: None,
                },
                now,
            )
            .await
            .unwrap();
    }
    sqlx::query("UPDATE zuse_brokeboy_model_requests SET state='settling',actual_micros=100000 WHERE request_id='inference:late-settlement'").execute(&pool).await.unwrap();
    clock.0.store(now + MODEL_HOLD_MS + 1000, Ordering::SeqCst);
    // Trigger independent wallet materialization, with no host maintenance.
    let balance = engine
        .call(
            "credits.balance",
            json!({"customerId":"user-native","feature":CREDIT_WALLET}),
        )
        .await
        .unwrap();
    // Every hold has returned: nothing was charged from an estimate.
    assert_eq!(balance["available"], available_before);
    let reservations = engine
        .call("reservations.list", json!({"customerId":"user-native"}))
        .await
        .unwrap();
    assert!(
        reservations
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["status"] == "expired" && r["onExpiry"] == "release")
    );
    sqlx::query("UPDATE zuse_brokeboy_model_requests SET expires_at=0 WHERE request_id IN ('inference:missing-final-usage','inference:late-settlement')").execute(&pool).await.unwrap();
    for (id, actual) in [
        ("missing-final-usage", None),
        ("late-settlement", Some(100_000_i64)),
    ] {
        sqlx::query("INSERT INTO zuse_inference_requests(account_id,request_id,chat_id,model,price_version,estimate_micros,state,actual_micros,created_at) VALUES('user-native',$1,'expiry-chat','fixture','v1',500000,'reconciliation',$2,0)").bind(id).bind(actual).execute(&pool).await.unwrap();
    }
    store.reconcile_inference().await.unwrap();
    let states: Vec<String> =
        sqlx::query_scalar("SELECT state FROM zuse_inference_requests ORDER BY request_id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(states, vec!["released", "released"]);
    // An expired reconciliation must also release; it must not pin funding forever.
    sqlx::query("UPDATE zuse_brokeboy_model_requests SET state='reconciliation' WHERE request_id='inference:missing-final-usage'").execute(&pool).await.unwrap();
    control
        .release_hosted_model("user-native", "inference:missing-final-usage")
        .await
        .unwrap();
    control.recover_model_requests("user-native").await.unwrap();
    control
        .sync_expired_model_requests("user-native")
        .await
        .unwrap();
    for id in ["inference:missing-final-usage", "inference:late-settlement"] {
        assert_eq!(
            control
                .settle_hosted_model("user-native", id, 100000)
                .await
                .unwrap_err()
                .code,
            "model_billing_window_closed"
        );
        control
            .release_hosted_model("user-native", id)
            .await
            .unwrap();
        control
            .release_hosted_model("user-native", id)
            .await
            .unwrap();
    }
    assert_eq!(
        control
            .native_balance("user-native")
            .await
            .unwrap()
            .unwrap()
            .credit_cents,
        balance_before
    );
    // These requests are permanently closed, including after later wallet funding.
    let pending = engine
        .call("reservations.list", json!({"customerId":"user-native"}))
        .await
        .unwrap();
    assert!(
        pending
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["status"] == "expired")
    );
    clock.0.store(clock_before, Ordering::SeqCst);
    let request = ModelReservation {
        request_id: "model-stream".into(),
        chat_id: "chat-one".into(),
        model: "hosted-model".into(),
        estimate_micros: 2_000_000,
        member: None,
    };
    let reservation = control
        .reserve_hosted_model("user-native", &request, now)
        .await
        .unwrap();
    assert_eq!(
        reservation,
        control
            .reserve_hosted_model("user-native", &request, now)
            .await
            .unwrap()
    );
    // The worker sleeps exactly until the held reservation expires.
    let floor = chrono::Utc::now().timestamp_millis();
    assert_eq!(
        control.native_next_due(floor).await.unwrap(),
        Some(now + 3_600_000)
    );
    assert_eq!(
        control
            .native_next_due(now + 3_600_000)
            .await
            .unwrap()
            .map(|d| d > now + 3_600_000),
        Some(true)
    );
    control
        .increase_hosted_model("user-native", &request.request_id, 3_000_000)
        .await
        .unwrap();
    control
        .settle_hosted_model("user-native", &request.request_id, 2_500_000)
        .await
        .unwrap();
    control
        .settle_hosted_model("user-native", &request.request_id, 2_500_000)
        .await
        .unwrap();
    assert!(
        control
            .settle_hosted_model("user-native", &request.request_id, 1_000_000)
            .await
            .is_err()
    );
    assert_eq!(
        control
            .native_balance("user-native")
            .await
            .unwrap()
            .unwrap()
            .credit_cents,
        750
    );
    let mut tasks = vec![];
    for i in 0..12 {
        let c = control.clone();
        tasks.push(tokio::spawn(async move {
            c.reserve_hosted_model(
                "user-native",
                &ModelReservation {
                    request_id: format!("race-{i}"),
                    chat_id: "chat".into(),
                    model: "model".into(),
                    estimate_micros: 2_500_000,
                    member: None,
                },
                now,
            )
            .await
            .is_ok()
        }));
    }
    let mut admitted = 0;
    for t in tasks {
        if t.await.unwrap() {
            admitted += 1;
        }
    }
    assert_eq!(admitted, 3);
    assert_eq!(
        control
            .native_balance("user-native")
            .await
            .unwrap()
            .unwrap()
            .credit_cents,
        0
    );

    // Simulate reply loss after the engine debit committed but before the host ACK.
    sqlx::query("UPDATE zuse_brokeboy_model_requests SET state='settling',expires_at=0 WHERE account_id='user-native' AND request_id='model-stream'").execute(&pool).await.unwrap();
    control.recover_model_requests("user-native").await.unwrap();
    let balance = control
        .native_balance("user-native")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(balance.credit_cents, 0);
    // Cloud computers use the period's machine minutes, never the model
    // balance. 140 awake hours of a 1 vCPU / 4 GB machine are 8,400 machine
    // minutes ($5 at the list rate); replaying the same segment is a no-op.
    let period: Value = sqlx::query_scalar("SELECT to_jsonb(p) FROM api_cloud_billing_periods p WHERE account_id='user-native' ORDER BY period_start DESC LIMIT 1").fetch_one(&pool).await.unwrap();
    assert_eq!(period["plan_id"], "cloud");
    assert_eq!(period["included_provider_cost_micros"], 20_000_000);
    let resource = json!({"accountId":"user-native","kind":"workspace","id":"compute-one"});
    let settle = |entry: &'static str, hours: i64| {
        let control = control.clone();
        let period = period.clone();
        let resource = resource.clone();
        async move {
            let mut tx = control.owned_transaction("user-native").await.unwrap();
            crate::billing::settlement::settle_segment(
                &mut tx,
                &resource,
                crate::billing::settlement::UsageIdentity {
                    provider: "boxd",
                    entry,
                    event: entry,
                    execution: entry,
                    machine: None,
                    awake_ms: Some(hours * 3_600_000),
                    excluded: None,
                },
                &period,
                now - 1000,
                now,
                5_000_000,
                1,
                4 * 1_048_576 * 1024,
                now,
            )
            .await
            .unwrap();
            tx.commit().await.unwrap();
        }
    };
    settle("compute-a", 140).await;
    settle("compute-a", 140).await;
    let summary = store.billing_summary("user-native", now).await.unwrap();
    assert_eq!(summary.plan.as_ref().unwrap().used_machine_minutes, 8_400);
    assert_eq!(
        control
            .native_balance("user-native")
            .await
            .unwrap()
            .unwrap()
            .credit_cents,
        0
    );
    let mut tx = pool.begin().await.unwrap();
    crate::billing::require_capacity(&mut tx, "user-native", now)
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    // Past the allowance the period holds: there is no pay as you go here.
    settle("compute-b", 500).await;
    let mut tx = pool.begin().await.unwrap();
    assert_eq!(
        crate::billing::require_capacity(&mut tx, "user-native", now)
            .await
            .unwrap_err()
            .code,
        "cloud_usage_hold"
    );
    tx.rollback().await.unwrap();
    let invoices: i64 = sqlx::query_scalar("SELECT count(*) FROM api_cloud_billing_outbox")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(invoices, 0, "embedded billing never exports overage");
    // An empty model balance refuses new model work.
    assert!(
        control
            .reserve_hosted_model(
                "user-native",
                &ModelReservation {
                    request_id: "late-blocked".into(),
                    chat_id: "chat".into(),
                    model: "model".into(),
                    estimate_micros: 1,
                    member: None
                },
                now
            )
            .await
            .is_err()
    );
    sqlx::query("UPDATE zuse_rust_control_owners SET backend='legacy' WHERE resource_kind='billing' AND resource_id='user-native'").execute(&pool).await.unwrap();
    assert!(control.native_portal("user-native").await.is_err());
    sqlx::query(
        "INSERT INTO zuse_rust_control_owners VALUES('billing','organization:policy','rust',1,0)",
    )
    .execute(&pool)
    .await
    .unwrap();
    control
        .enroll_native("organization:policy", false, now)
        .await
        .unwrap();
    engine.call("credits.grant",json!({"customerId":"organization:policy","feature":CREDIT_WALLET,"amount":"1","origin":"purchase","sourceId":"policy-fixture","idempotencyKey":"policy-fixture"})).await.unwrap();
    let store = crate::store::Store::from_pool(pool.clone()).with_billing_control(control.clone());
    crate::inference::tests::policy_withdrawal_during_reservation(store, &pool).await;
    assert_eq!(
        control
            .wallet_available_micros("organization:policy")
            .await
            .unwrap(),
        1_000_000
    );
    control.close_native_billing().await.unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i32>("SELECT 1")
            .fetch_one(&pool)
            .await
            .unwrap(),
        1
    );
    pool.close().await;
    task.abort();
    sqlx::raw_sql(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn workspace_agreement_preview_assignment_expiry_and_private_checkout() {
    use zuse_protocol::workspace_agreement::*;
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap();
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("localhost" | "127.0.0.1")
    ));
    let admin = PgPool::connect(&url).await.unwrap();
    let schema = format!("agreement_{}", uuid::Uuid::new_v4().simple());
    sqlx::raw_sql(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let mut scoped = reqwest::Url::parse(&url).unwrap();
    scoped
        .query_pairs_mut()
        .append_pair("options", &format!("-csearch_path={schema}"));
    let pool = PgPoolOptions::new()
        .max_connections(8)
        .connect(scoped.as_str())
        .await
        .unwrap();
    for sql in [
        include_str!("../../../../migrations/0000_application.sql"),
        include_str!("../../../../migrations/0001_control_plane.sql"),
        MIGRATION,
        include_str!("../../../../migrations/0071_workspace_agreements.sql"),
    ] {
        sqlx::raw_sql(sql).execute(&pool).await.unwrap();
    }
    let owner = "organization:partner";
    sqlx::query("INSERT INTO zuse_rust_control_owners VALUES('billing',$1,'rust',1,0)")
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        axum::serve(
            listener,
            Router::new().route("/customers", post(create_customer)),
        )
        .await
        .unwrap()
    });
    let mut options =
        brokeboy::stripe::StripeOptions::new("sk_test_fixture".into(), "whsec_fixture".into());
    options.api_base = base;
    let provider: Arc<dyn PaymentProvider> = Arc::new(
        Providers::new(
            "stripe".into(),
            vec![Arc::new(brokeboy::stripe::Stripe::new(options).unwrap())],
        )
        .unwrap(),
    );
    let engine = Billing::open(
        DatabaseConnection {
            driver: Dialect::Postgres,
            url: scoped.to_string(),
            max_connections: Some(4),
            acquire_timeout_ms: Some(3000),
        },
        BillingOptions {
            provider: Some(provider.clone()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let native = NativeBilling {
        engine: engine.into(),
        environment: Environment::Test,
        provider,
        accounts: HashSet::from([owner.into()]),
        default_provider: "stripe".into(),
        return_origin: "https://api.example.test".into(),
        automatic_tax: false,
        signer: Some(signer()),
        portal_configuration: None,
    };
    let control =
        BillingControl::from_pool(pool.clone(), vec![owner.into()]).with_native_billing(native);
    control.publish_native_catalog(json!({"features":[{"id":CREDIT_WALLET,"kind":"consumable"}],"plans":[{"id":"partner-v1","name":"Negotiated platform","public":false,"kind":"subscription","currency":"usd","amount":"73","interval":"month","items":[]}]}),0).await.unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    control.enroll_native(owner, false, now).await.unwrap();
    let mut terms = crate::billing::native::agreements::tests::partner();
    terms.price_micros = 73_000_000;
    terms.included_machine_minutes = 0;
    terms.capabilities.hosted_compute = false;
    let request = AgreementAssignment {
        agreement: terms.clone(),
        effective_at: now,
        ends_at: Some(now + 60000),
        expected_revision: 0,
        idempotency_key: "negotiated-v1".into(),
        reason: "Partner agreement fixture".into(),
    };
    let preview = control
        .assign_workspace_agreement(owner, request.clone(), true, now)
        .await
        .unwrap();
    assert_eq!(preview["preview"], true);
    assert_eq!(control.workspace_agreement(owner, now).await.unwrap(), None);
    control
        .assign_workspace_agreement(owner, request.clone(), false, now)
        .await
        .unwrap();
    let replay = control
        .assign_workspace_agreement(owner, request.clone(), false, now)
        .await
        .unwrap();
    assert_eq!(replay["duplicate"], true);
    assert_eq!(
        control.workspace_agreement(owner, now).await.unwrap(),
        Some(terms.clone())
    );
    assert_eq!(
        control
            .require_workspace_capability(owner, "own-machines", now)
            .await
            .unwrap_err()
            .code,
        "workspace_platform_subscription_required"
    );

    sqlx::query("INSERT INTO api_entitlements(entitlement_id,account_id,kind,offer_id,provider,status,paid_through,created_at,updated_at) VALUES('partner-platform',$1,'cloud-workspace','partner-v1','stripe','active',$2,$3,$3)").bind(owner).bind(now+60000).bind(now).execute(&pool).await.unwrap();
    assert_eq!(
        control.wallet_available_micros(owner).await.unwrap(),
        0,
        "the arbitrary partner fee does not create credits"
    );
    control
        .require_workspace_capability(owner, "own-machines", now)
        .await
        .unwrap();
    control
        .require_workspace_capability(owner, "byok", now)
        .await
        .unwrap();

    assert_eq!(
        control.wallet_available_micros(owner).await.unwrap(),
        0,
        "own-machine and BYOK entitlement checks do not spend or grant credits"
    );
    assert!(
        control
            .require_workspace_capability(owner, "hosted-compute", now)
            .await
            .is_err()
    );
    assert!(
        control
            .require_workspace_capability(owner, "byok", now + 60000)
            .await
            .is_err()
    );
    assert_eq!(
        control
            .workspace_agreement(owner, now + 60000)
            .await
            .unwrap(),
        Some(terms)
    ); // billing stays readable
    assert_eq!(
        control
            .native_checkout(owner, "another-partners-plan", now, Some("foreign"))
            .await
            .unwrap_err()
            .code,
        "workspace_agreement_offer_denied"
    );
    let mut conflict = request;
    conflict.reason = "different intent".into();
    assert_eq!(
        control
            .assign_workspace_agreement(owner, conflict, false, now)
            .await
            .unwrap_err()
            .code,
        "billing_idempotency_conflict"
    );
    assert_eq!(
        control
            .workspace_agreement("organization:other", now)
            .await
            .unwrap(),
        None,
        "without an agreement a workspace buys the public plans"
    );
    control.close_native_billing().await.unwrap();
    task.abort();
    pool.close().await;
    sqlx::raw_sql(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
}
