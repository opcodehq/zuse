use super::*;
use axum::{
    Json, Router,
    extract::{Form, State},
    http::HeaderMap,
    routing::{get, post},
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
#[derive(Default)]
struct Fixture {
    forms: Mutex<Vec<(String, HashMap<String, String>)>>,
    sub: Mutex<Value>,
    replays: Mutex<HashMap<String, Value>>,
}
struct CustomerProof;
impl PaymentProvider for CustomerProof {
    fn provider_id(&self) -> &str {
        "stripe"
    }
    fn execute(&self, _: PaymentCommand) -> BillingFuture<'_, Value> {
        Box::pin(async { Ok(json!({"stripeCustomerId":"cus_seats","providerEvents":[]})) })
    }
    fn verify(
        &self,
        _: BTreeMap<String, String>,
        body: Vec<u8>,
    ) -> BillingFuture<'_, Option<ProviderEvent>> {
        Box::pin(async move { serde_json::from_slice(&body).map(Some).map_err(|_| bad()) })
    }
    fn reconcile(&self, event: ProviderEvent) -> BillingFuture<'_, ProviderEvent> {
        Box::pin(async move { Ok(event) })
    }
}
fn subscription() -> Value {
    json!({"id":"sub_seats","customer":"cus_seats","livemode":false,"status":"active","pending_update":null,"schedule":null,"latest_invoice":{"status":"paid"},"metadata":{"zuse_seat_price_id":"price_seats","brokeboy_customer":"user","brokeboy_environment":"test"},"items":{"data":[{"id":"si_base","price":{"id":"price_base"},"quantity":1,"current_period_end":chrono::Utc::now().timestamp()+86400},{"id":"si_seats","price":{"id":"price_seats"},"quantity":3}]}})
}
async fn start() -> (Arc<Fixture>, SeatStripe, tokio::task::JoinHandle<()>) {
    let fixture = Arc::new(Fixture::default());
    *fixture.sub.lock().unwrap() = subscription();
    let router=Router::new()
        .route("/v1/prices/price_base",get(||async{Json(json!({"active":true,"livemode":false,"currency":"usd","unit_amount":4000,"recurring":{"interval":"month","usage_type":"licensed"}}))}))
        .route("/v1/prices/price_seats",get(||async{Json(json!({"active":true,"livemode":false,"currency":"usd","unit_amount":1000,"recurring":{"interval":"month","usage_type":"licensed"}}))}))
        .route("/v1/subscriptions/sub_seats",get(|State(f):State<Arc<Fixture>>|async move{Json(f.sub.lock().unwrap().clone())}).post(|State(f):State<Arc<Fixture>>,headers:HeaderMap,Form(form):Form<HashMap<String,String>>|async move{
            let key=headers["idempotency-key"].to_str().unwrap().to_owned();
            if let Some(saved)=f.replays.lock().unwrap().get(&key).cloned(){return Json(saved);}
            f.forms.lock().unwrap().push(("update".into(),form));
            let mut sub=f.sub.lock().unwrap();sub["pending_update"]=json!({"expires_at":1});sub["latest_invoice"]["status"]=json!("open");let saved=sub.clone();f.replays.lock().unwrap().insert(key,saved.clone());Json(saved)
        }))
        .route("/v1/checkout/sessions",post(|State(f):State<Arc<Fixture>>,Form(form):Form<HashMap<String,String>>|async move{f.forms.lock().unwrap().push(("checkout".into(),form));Json(json!({"id":"cs_seats","url":"https://checkout.stripe.com/seats"}))}))
        .route("/v1/invoices/create_preview",post(|State(f):State<Arc<Fixture>>,Form(form):Form<HashMap<String,String>>|async move{f.forms.lock().unwrap().push(("preview".into(),form));Json(json!({"amount_due":1500,"currency":"usd"}))}))
        .route("/v1/subscription_schedules",post(||async{Json(json!({"id":"sched_seats","current_phase":{"start_date":1000,"end_date":2000}}))}))
        .route("/v1/subscription_schedules/sched_seats",get(||async{let now=chrono::Utc::now().timestamp();Json(json!({"id":"sched_seats","phases":[{"start_date":now-86400,"end_date":now+86400,"metadata":{"zuse_seat_price_id":"price_seats"},"items":[{"price":"price_base","quantity":1},{"price":"price_seats","quantity":3}]},{"start_date":now+86400,"end_date":now+172800,"metadata":{"zuse_seat_price_id":"price_seats"},"items":[{"price":"price_base","quantity":1},{"price":"price_seats","quantity":3}]}]}))}).post(|State(f):State<Arc<Fixture>>,Form(form):Form<HashMap<String,String>>|async move{f.forms.lock().unwrap().push(("schedule".into(),form));Json(json!({"id":"sched_seats"}))})).with_state(fixture.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (
        fixture,
        SeatStripe {
            inner: Arc::new(CustomerProof),
            key: Zeroizing::new("sk_test_fixture".into()),
            http: reqwest::Client::new(),
            origin,
        },
        task,
    )
}
fn input(quantity: u32) -> Value {
    json!({"customerId":"user","subscriptionId":"sub_seats","planId":"enterprise-v1","successUrl":"https://fixture.invalid/complete","automaticTax":false,"workspaceSeats":{"priceId":"price_seats","unitPriceMicros":10000000,"quantity":quantity},"plan":{"id":"enterprise-v1","version":"v1","stripePriceId":"price_base","amount":"40","interval":"month"}})
}
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn seat_line_checkout_update_preview_schedule_and_wallet_are_independent() {
    use brokeboy::core::models::DatabaseConnection;
    use brokeboy::core::schema::Dialect;
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap();
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("localhost" | "127.0.0.1")
    ));
    let admin = PgPool::connect(&url).await.unwrap();
    let schema = format!("seat_billing_{}", uuid::Uuid::new_v4().simple());
    sqlx::raw_sql(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let mut scoped = reqwest::Url::parse(&url).unwrap();
    scoped
        .query_pairs_mut()
        .append_pair("options", &format!("-csearch_path={schema}"));
    let pool = PgPool::connect(scoped.as_str()).await.unwrap();
    sqlx::raw_sql(include_str!("../../../../migrations/0000_application.sql"))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::raw_sql(include_str!(
        "../../../../migrations/0001_control_plane.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(super::super::MIGRATION)
        .execute(&pool)
        .await
        .unwrap();
    let (fixture, adapter, task) = start().await;
    let adapter: Arc<dyn PaymentProvider> = Arc::new(adapter);
    let engine = Billing::open(
        DatabaseConnection {
            driver: Dialect::Postgres,
            url: scoped.to_string(),
            max_connections: Some(4),
            acquire_timeout_ms: Some(3000),
        },
        BillingOptions {
            provider: Some(adapter),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    engine.call("catalog.publish",json!({"catalog":{"features":[{"id":CREDIT_WALLET,"kind":"consumable"}],"plans":[{"id":"enterprise-v1","name":"Enterprise","public":false,"kind":"subscription","currency":"usd","amount":"40","interval":"month","stripePriceId":"price_base","seatPriceId":"price_seats","items":[{"feature":CREDIT_WALLET,"included":"10","reset":"month"}]}]},"expectedRevision":0})).await.unwrap();
    engine
        .call(
            "customers.create",
            json!({"id":"user","idempotencyKey":"customer"}),
        )
        .await
        .unwrap();
    let mut checkout = input(3);
    checkout.as_object_mut().unwrap().remove("plan");
    checkout["provider"] = json!("stripe");
    checkout["idempotencyKey"] = json!("checkout-once");
    let a = engine
        .call("subscriptions.checkout", checkout.clone())
        .await
        .unwrap();
    let b = engine
        .call("subscriptions.checkout", checkout)
        .await
        .unwrap();
    assert_eq!(a["id"], b["id"]);
    assert_eq!(
        fixture
            .forms
            .lock()
            .unwrap()
            .iter()
            .filter(|(kind, _)| kind == "checkout")
            .count(),
        1
    );
    let now = chrono::Utc::now().timestamp_millis();
    let event = json!({"id":"seat-event-one","type":"subscription.updated","customerId":"user","data":{"planId":"enterprise-v1","subscription":{"id":"sub_seats","stripeSubscriptionId":"sub_seats","status":"active","provider":"stripe","periodStart":now-1000,"periodEnd":now+86400000,"paidThrough":now+86400000,"quantity":"3"}}});
    // Canonical base qty1, even though three paid seats are attached.
    *fixture.sub.lock().unwrap() = subscription();
    for _ in 0..2 {
        engine
            .webhook(BTreeMap::new(), serde_json::to_vec(&event).unwrap())
            .await
            .unwrap();
        engine
            .call("maintenance.run", json!({"customerId":"user","limit":100}))
            .await
            .unwrap();
    }
    let mut change = input(5);
    let quote_at = chrono::Utc::now().timestamp() - 120;
    change["prorationDate"] = json!(quote_at);
    change.as_object_mut().unwrap().remove("plan");
    change["idempotencyKey"] = json!("preview-five");
    let preview = engine
        .call("subscriptions.preview", change.clone())
        .await
        .unwrap();
    assert_eq!(preview["result"]["paidSeatQuantity"], 3);
    assert_eq!(preview["result"]["amountDue"], 1500);
    assert_eq!(preview["result"]["prorationDate"], quote_at);
    change["idempotencyKey"] = json!("update-five");
    engine
        .call("subscriptions.update", change.clone())
        .await
        .unwrap();
    engine
        .call("subscriptions.update", change.clone())
        .await
        .unwrap();
    assert_eq!(
        fixture
            .forms
            .lock()
            .unwrap()
            .iter()
            .filter(|(kind, _)| kind == "update")
            .count(),
        1
    );
    change["idempotencyKey"] = json!("preview-pending-five");
    let pending = engine
        .call("subscriptions.preview", change.clone())
        .await
        .unwrap();
    assert_eq!(pending["result"]["paidSeatQuantity"], 3);
    // An old successful update receipt is not current capacity after a later downscale.
    {
        let mut current = subscription();
        current["items"]["data"][1]["quantity"] = json!(2);
        *fixture.sub.lock().unwrap() = current;
    }
    change["idempotencyKey"] = json!("update-five");
    engine
        .call("subscriptions.update", change.clone())
        .await
        .unwrap();
    change["idempotencyKey"] = json!("preview-after-downscale");
    let fresh = engine
        .call("subscriptions.preview", change.clone())
        .await
        .unwrap();
    assert_eq!(fresh["result"]["paidSeatQuantity"], 2);
    assert_eq!(
        fixture
            .forms
            .lock()
            .unwrap()
            .iter()
            .filter(|(kind, _)| kind == "update")
            .count(),
        1
    );
    let balance = engine
        .call(
            "credits.balance",
            json!({"customerId":"user","feature":CREDIT_WALLET}),
        )
        .await
        .unwrap();
    assert_eq!(balance["available"], "10");
    let subs = engine
        .call("subscriptions.list", json!({"customerId":"user"}))
        .await
        .unwrap();
    assert_eq!(subs[0]["quantity"], "1");
    assert_eq!(subs[0]["workspaceSeatQuantity"], 3);
    // Paid seat growth changes its separate canonical field, never the grant multiplier.
    {
        let mut current = subscription();
        current["items"]["data"][1]["quantity"] = json!(5);
        *fixture.sub.lock().unwrap() = current;
    }
    let mut renewed = event.clone();
    renewed["id"] = json!("seat-event-two");
    engine
        .webhook(BTreeMap::new(), serde_json::to_vec(&renewed).unwrap())
        .await
        .unwrap();
    engine
        .call("maintenance.run", json!({"customerId":"user","limit":100}))
        .await
        .unwrap();
    let same_balance = engine
        .call(
            "credits.balance",
            json!({"customerId":"user","feature":CREDIT_WALLET}),
        )
        .await
        .unwrap();
    assert_eq!(same_balance["available"], "10");
    let updated_subs = engine
        .call("subscriptions.list", json!({"customerId":"user"}))
        .await
        .unwrap();
    assert_eq!(updated_subs[0]["workspaceSeatQuantity"], 5);
    fixture.sub.lock().unwrap()["schedule"] = json!("sched_seats");
    let mut synchronize = change.clone();
    synchronize["workspaceSeats"]["syncScheduleOnly"] = json!(true);
    synchronize["idempotencyKey"] = json!("paid-five-future-phases");
    engine
        .call("subscriptions.update", synchronize)
        .await
        .unwrap();
    {
        let forms = fixture.forms.lock().unwrap();
        let sync = &forms
            .iter()
            .rev()
            .find(|(kind, _)| kind == "schedule")
            .unwrap()
            .1;
        assert_eq!(sync["proration_behavior"], "none");
        assert_eq!(sync["phases[0][items][0][quantity]"], "1");
        assert_eq!(sync["phases[1][items][1][quantity]"], "5");
    }
    fixture.sub.lock().unwrap()["schedule"] = Value::Null;
    assert_eq!(updated_subs[0]["quantity"], "1");
    let mut schedule = change;
    schedule["idempotencyKey"] = json!("schedule-five");
    schedule["phases"] = json!([{"planId":"enterprise-v1","iterations":1}]);
    engine
        .call("subscriptions.schedule", schedule)
        .await
        .unwrap();
    let forms = fixture.forms.lock().unwrap();
    let checkout = &forms.iter().find(|(kind, _)| kind == "checkout").unwrap().1;
    assert_eq!(checkout["line_items[0][quantity]"], "1");
    assert_eq!(checkout["line_items[1][quantity]"], "3");
    assert_eq!(checkout["metadata[brokeboy_quantity]"], "1");
    let update = &forms.iter().find(|(kind, _)| kind == "update").unwrap().1;
    assert_eq!(update["items[0][quantity]"], "1");
    assert_eq!(update["items[1][quantity]"], "5");
    let preview = &forms.iter().find(|(kind, _)| kind == "preview").unwrap().1;
    assert_eq!(preview["subscription_details[items][0][quantity]"], "1");
    assert_eq!(preview["subscription_details[items][1][quantity]"], "5");
    assert_eq!(
        preview["subscription_details[proration_date]"],
        quote_at.to_string()
    );
    assert_eq!(
        forms.iter().find(|(kind, _)| kind == "update").unwrap().1["proration_date"],
        quote_at.to_string()
    );
    let schedule = &forms.iter().find(|(kind, _)| kind == "schedule").unwrap().1;
    assert_eq!(schedule["phases[1][items][0][quantity]"], "1");
    assert_eq!(schedule["phases[1][items][1][quantity]"], "5");
    drop(forms);
    let after_sync = engine
        .call(
            "credits.balance",
            json!({"customerId":"user","feature":CREDIT_WALLET}),
        )
        .await
        .unwrap();
    assert_eq!(
        after_sync["available"], "10",
        "future-phase synchronization cannot multiply wallet grants"
    );
    engine.close().await.unwrap();
    task.abort();
    pool.close().await;
    sqlx::raw_sql(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
}
