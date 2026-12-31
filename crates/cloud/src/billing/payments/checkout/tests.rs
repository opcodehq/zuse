use super::*;
use crate::{
    auth::{Identity, Membership, MembershipRole, Principal},
    routes::{AppState, router},
};
use async_trait::async_trait;
use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::{Form, Path, Query, State},
    http::{HeaderMap, Request, StatusCode},
    routing::{get, post},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use sqlx::postgres::PgPoolOptions;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use tower::ServiceExt;
use zuse_protocol::cloud_billing::plans::CLOUD_OFFER;
struct Provider {
    customers: Mutex<HashMap<String, String>>,
    keys: Mutex<HashMap<String, String>>,
    forms: Mutex<Vec<HashMap<String, String>>>,
    creates: AtomicUsize,
    fail_create: AtomicBool,
    receipt_reads: AtomicUsize,
    list_mode: AtomicUsize,
    /// Billing's single control connection: free while Stripe is called
    /// (DB-6). Probed from inside the fake Stripe.
    probe: Mutex<Option<PgPool>>,
    probes: AtomicUsize,
    held: AtomicUsize,
    /// Every request to start the plan early: its form.
    starts: Mutex<Vec<HashMap<String, String>>>,
    declines: AtomicBool,
}
/// Takes billing's only control connection from inside a Stripe call; fails
/// when the caller holds it across the call (ZUSE-78).
async fn probe(f: &Provider) {
    let Some(pool) = f.probe.lock().unwrap().clone() else {
        return;
    };
    f.probes.fetch_add(1, Ordering::SeqCst);
    let free = tokio::time::timeout(Duration::from_secs(1), pool.acquire()).await;
    if !matches!(free, Ok(Ok(_))) {
        f.held.fetch_add(1, Ordering::SeqCst);
    }
}
fn authorized(headers: &HeaderMap) {
    assert_eq!(headers["authorization"], "Bearer fixture-key");
}
async fn customer(
    State(f): State<Arc<Provider>>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> Result<Json<Value>, StatusCode> {
    authorized(&h);
    let owner = f
        .customers
        .lock()
        .unwrap()
        .get(&id)
        .cloned()
        .ok_or(StatusCode::NOT_FOUND)?;
    Ok(Json(json!({"id":id,"metadata":{"account_id":owner}})))
}
async fn create_customer(
    State(f): State<Arc<Provider>>,
    h: HeaderMap,
    Form(form): Form<HashMap<String, String>>,
) -> Result<Json<Value>, StatusCode> {
    authorized(&h);
    f.creates.fetch_add(1, Ordering::SeqCst);
    let owner = &form["metadata[account_id]"];
    let key = h["idempotency-key"].to_str().unwrap();
    let id = f
        .keys
        .lock()
        .unwrap()
        .entry(key.into())
        .or_insert_with(|| format!("cus_{}", owner.replace(':', "_")))
        .clone();
    f.customers
        .lock()
        .unwrap()
        .insert(id.clone(), owner.clone());
    if f.fail_create.swap(false, Ordering::SeqCst) {
        return Err(StatusCode::INTERNAL_SERVER_ERROR);
    }
    Ok(Json(json!({"id":id,"metadata":{"account_id":owner}})))
}
async fn customer_page(
    State(f): State<Arc<Provider>>,
    Query(query): Query<HashMap<String, String>>,
    h: HeaderMap,
) -> Json<Value> {
    authorized(&h);
    assert_eq!(query["limit"], "100");
    let page = match f.list_mode.load(Ordering::SeqCst) {
        1 if !query.contains_key("starting_after") => {
            json!({"data":[{"id":"cus_unrelated","metadata":{"account_id":"unrelated"}}],"has_more":true})
        }
        1 => {
            assert_eq!(query["starting_after"], "cus_unrelated");
            json!({"data":[{"id":"cus_recovered","metadata":{"account_id":"user-recovery"}}],"has_more":false})
        }
        2 => {
            json!({"data":[{"id":"cus_one","metadata":{"account_id":"user-ambiguous"}},{"id":"cus_two","metadata":{"account_id":"user-ambiguous"}}],"has_more":false})
        }
        _ => json!({"data":[],"has_more":false}),
    };
    Json(page)
}
async fn checkout(
    State(f): State<Arc<Provider>>,
    h: HeaderMap,
    Form(form): Form<HashMap<String, String>>,
) -> Json<Value> {
    authorized(&h);
    probe(&f).await;
    assert_eq!(form["mode"], "subscription");
    assert_eq!(form["line_items[0][price]"], "price_cloud");
    assert_eq!(form["line_items[0][quantity]"], "1");
    assert_eq!(form["line_items[1][price]"], "price_meter");
    assert!(!form.contains_key("line_items[1][quantity]"));
    assert_eq!(form["metadata[account_id]"], form["client_reference_id"]);
    assert_eq!(form["subscription_data[metadata][offer_id]"], CLOUD_OFFER);
    assert_eq!(form["automatic_tax[enabled]"], "true");
    assert_eq!(form["billing_address_collection"], "required");
    assert!(form["success_url"].ends_with("checkout_id={CHECKOUT_SESSION_ID}"));
    let owner = f
        .customers
        .lock()
        .unwrap()
        .get(&form["customer"])
        .cloned()
        .unwrap();
    assert_eq!(owner, form["client_reference_id"]);
    f.forms.lock().unwrap().push(form);
    Json(json!({"url":"https://stripe.example.test/checkout/fixture"}))
}
async fn receipt(
    State(f): State<Arc<Provider>>,
    Path(id): Path<String>,
    h: HeaderMap,
) -> Json<Value> {
    authorized(&h);
    f.receipt_reads.fetch_add(1, Ordering::SeqCst);
    Json(
        json!({"id":id,"client_reference_id":if id=="cs_original"{"user-alice"}else{"foreign"},"amount_total":4000,"currency":"usd","created":1800000000,"payment_status":"paid","status":"complete"}),
    )
}
async fn subscription(
    State(f): State<Arc<Provider>>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Json<Value> {
    authorized(&h);
    probe(&f).await;
    let now = chrono::Utc::now().timestamp();
    let week = id == "sub-week" && f.starts.lock().unwrap().len() < 2;
    let (owner, customer) = if id == "sub-ui" {
        ("user-ui", "cus_user-ui")
    } else {
        ("user-alice", "cus_original")
    };
    Json(
        json!({"id":id,"status":if week{"trialing"}else{"active"},"currency":"usd","customer":{"id":customer,"metadata":{"account_id":owner}},"metadata":{"account_id":owner,"offer_id":CLOUD_OFFER},"items":{"data":[{"price":{"id":"price_cloud","currency":"usd","unit_amount":2000},"current_period_start":now-10,"current_period_end":now+86400}]}}),
    )
}
/// Declines the first payment and takes the second.
async fn start(
    State(f): State<Arc<Provider>>,
    h: HeaderMap,
    Form(form): Form<HashMap<String, String>>,
) -> Json<Value> {
    authorized(&h);
    probe(&f).await;
    f.starts.lock().unwrap().push(form);
    Json(if f.declines.swap(false, Ordering::SeqCst) {
        json!({"status":"trialing","pending_update":{"expires_at":1},"latest_invoice":{"hosted_invoice_url":"https://invoice.example.test/i/1"}})
    } else {
        json!({"status":"active","pending_update":null,"latest_invoice":{"amount_paid":2000,"currency":"usd"}})
    })
}
async fn page(app: &Router, request: Request<Body>) -> (StatusCode, String) {
    let response = app.clone().oneshot(request).await.unwrap();
    assert_eq!(response.headers()["cache-control"], "no-store");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}
struct Accounts;
#[async_trait]
impl Identity for Accounts {
    async fn verify(&self, token: &str) -> Result<Principal, ApiError> {
        if !["alice", "bob", "admin", "member", "billing", "dev-user"].contains(&token) {
            return Err(ApiError::unauthorized("invalid_workos_token"));
        }
        Ok(Principal {
            account_id: if token == "dev-user" {
                "user-ui".into()
            } else {
                format!("user-{token}")
            },
        })
    }
    async fn membership(&self, account: &str, org: &str) -> Result<Membership, ApiError> {
        let role = account.strip_prefix("user-").unwrap_or("");
        if org != "org-team" || !["admin", "member", "billing"].contains(&role) {
            return Err(ApiError::forbidden("organization_access_denied"));
        }
        Ok(Membership {
            id: role.into(),
            user_id: account.into(),
            organization_id: org.into(),
            status: "active".into(),
            role: MembershipRole { slug: role.into() },
        })
    }
}
fn signer() -> TicketSigner {
    let key = ed25519_dalek::SigningKey::from_bytes(&[19; 32]);
    TicketSigner::from_jwk(&json!({"kty":"OKP","crv":"Ed25519","d":URL_SAFE_NO_PAD.encode([19;32]),"x":URL_SAFE_NO_PAD.encode(key.verifying_key().as_bytes())}).to_string(),"https://api-rust.zuse.sh").unwrap()
}
async fn post_checkout(
    app: &Router,
    token: &str,
    scope: Option<&str>,
    offer: &str,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method("POST")
        .uri("/v1/billing/checkout")
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json");
    if let Some(scope) = scope {
        request = request.header("x-zuse-workspace", scope);
    }
    let response = app
        .clone()
        .oneshot(
            request
                .body(Body::from(json!({"offerId":offer}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.headers()["cache-control"], "no-store");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}
async fn activate(store: &Store, id: &str) -> Value {
    deliver(store, json!({"id":format!("activation-{id}"),"type":"customer.subscription.created","data":{"object":{"id":id}}})).await
}
async fn deliver(store: &Store, event: Value) -> Value {
    let now = chrono::Utc::now().timestamp_millis();
    let body = event.to_string();
    use hmac::{Hmac, Mac};
    use sha2::Sha256;
    let timestamp = (now / 1000).to_string();
    let mut mac = Hmac::<Sha256>::new_from_slice(b"whsec_fixture").unwrap();
    mac.update(format!("{timestamp}.{body}").as_bytes());
    let digest = mac
        .finalize()
        .into_bytes()
        .iter()
        .map(|v| format!("{v:02x}"))
        .collect::<String>();
    let mut headers = HeaderMap::new();
    headers.insert(
        "stripe-signature",
        format!("t={timestamp},v1={digest}").parse().unwrap(),
    );
    store
        .billing_webhook(Some("stripe"), &headers, body.as_bytes(), now)
        .await
        .unwrap()
}

#[test]
fn checkout_ticket_cannot_be_replaced_by_runtime_ticket_or_expired_proof() {
    let signer = signer();
    let now = 1_800_000_000_000;
    let ticket = signer.checkout("user-alice", CLOUD_OFFER, now).unwrap();
    let claims = signer.verify_checkout(&ticket, now).unwrap();
    assert_eq!(claims["sub"], "user-alice");
    assert_eq!(claims["offerId"], CLOUD_OFFER);
    assert!(signer.verify_checkout(&ticket, now + 86400000).is_err());
    assert!(
        signer
            .verify_checkout(
                &signer
                    .runtime("user-alice", "ws", 1, 1, now + 900000)
                    .unwrap(),
                now
            )
            .is_err()
    );
    assert!(signer.verify_checkout(&(ticket + "corrupt"), now).is_err());
}
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn checkout_reuses_identities_recovers_customers_and_activates_subscription() {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL")
        .expect("Explicit isolated PostgreSQL required");
    assert!(matches!(
        Url::parse(&url).unwrap().host_str(),
        Some("127.0.0.1" | "localhost" | "::1")
    ));
    let admin = PgPool::connect(&url).await.unwrap();
    let schema = format!("billing_checkout_{}", uuid::Uuid::new_v4().simple());
    sqlx::raw_sql(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let copy = schema.clone();
    let pool = PgPoolOptions::new()
        .max_connections(5)
        .after_connect(move |conn, _| {
            let schema = copy.clone();
            Box::pin(async move {
                sqlx::query(&format!("SET search_path={schema}"))
                    .execute(conn)
                    .await?;
                Ok(())
            })
        })
        .connect(&url)
        .await
        .unwrap();
    sqlx::raw_sql(include_str!(
        "../../../../tests/fixtures/legacy-catalog.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(include_str!("../../../../tests/fixtures/billing.sql"))
        .execute(&pool)
        .await
        .unwrap();
    sqlx::raw_sql(crate::jobs::MIGRATION)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::raw_sql("ALTER TABLE api_entitlements ADD COLUMN period_start bigint; ALTER TABLE api_entitlements ADD COLUMN ended_at bigint; UPDATE api_entitlements SET status='ended'; ALTER TABLE api_cloud_billing_periods ADD COLUMN price_catalog_version text; ALTER TABLE api_cloud_billing_periods ADD COLUMN created_at bigint; ALTER TABLE api_cloud_billing_periods ADD UNIQUE(account_id,period_start); CREATE TABLE api_billing_events(provider text,event_id text,payload text,received_at bigint,processed_at bigint,PRIMARY KEY(provider,event_id)); CREATE TABLE api_stripe_customers(account_id text PRIMARY KEY,customer_id text UNIQUE,created_at bigint NOT NULL,generation integer NOT NULL DEFAULT 0,reservation_created_at bigint,recovery_cursor text,recovery_matches jsonb NOT NULL DEFAULT '[]',recovery_complete boolean NOT NULL DEFAULT FALSE,recovery_attempted_at bigint,recovery_lease_until bigint NOT NULL DEFAULT 0); INSERT INTO api_stripe_customers(account_id,customer_id,created_at) VALUES('user-alice','cus_original',100); INSERT INTO zuse_rust_control_owners VALUES('billing','user-alice','rust',1,0),('billing','user-bob','rust',1,0),('billing','user-ui','rust',1,0),('billing','organization:org-team','rust',1,0)").execute(&pool).await.unwrap();
    let fixture = Arc::new(Provider {
        customers: Mutex::new(HashMap::from([
            ("cus_original".into(), "user-alice".into()),
            ("cus_recovered".into(), "user-recovery".into()),
        ])),
        keys: Mutex::new(HashMap::new()),
        forms: Mutex::new(vec![]),
        creates: AtomicUsize::new(0),
        fail_create: AtomicBool::new(false),
        receipt_reads: AtomicUsize::new(0),
        list_mode: AtomicUsize::new(0),
        probe: Mutex::new(None),
        probes: AtomicUsize::new(0),
        held: AtomicUsize::new(0),
        starts: Mutex::new(vec![]),
        declines: AtomicBool::new(true),
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}/", listener.local_addr().unwrap());
    let server = tokio::spawn(
        axum::serve(
            listener,
            Router::new()
                .route("/customers", post(create_customer).get(customer_page))
                .route("/customers/{id}", get(customer))
                .route("/checkout/sessions", post(checkout))
                .route("/checkout/sessions/{id}", get(receipt))
                .route("/subscriptions/{id}", get(subscription).post(start))
                .with_state(fixture.clone()),
        )
        .into_future(),
    );
    let stripe = Arc::new(StripePortal {
        meter_price: None,
        credit_price: None,
        http: ProviderHttp {
            client: Client::new(),
            origin: Url::parse(&origin).unwrap(),
            secret: Zeroizing::new("fixture-key".into()),
        },
        return_url: "https://api-rust.zuse.sh".into(),
        configuration: None,
        events: Some(events::EventConfig::fixture("whsec_fixture", "price_cloud")),
        checkout: Some(ProviderCheckout {
            trial_fee: Some("price_first_week".into()),
            offers: HashMap::from([(CLOUD_OFFER.into(), "price_cloud".into())]),
            overage: Some("price_meter".into()),
            automatic_tax: true,
        }),
    });
    let providers = PaymentProviders::new("stripe".into(), vec![stripe.clone()])
        .unwrap()
        .with_checkout(signer());
    // Billing runs on one control connection (and one for receipts), as
    // small as serve's pools get: a transaction held across a Stripe call or
    // across another acquire shows up as a failed probe or a timeout.
    let single = |schema: String| {
        PgPoolOptions::new()
            .max_connections(1)
            .acquire_timeout(Duration::from_secs(5))
            .after_connect(move |conn, _| {
                let schema = schema.clone();
                Box::pin(async move {
                    sqlx::query(&format!("SET search_path={schema}"))
                        .execute(conn)
                        .await?;
                    Ok(())
                })
            })
            .connect_lazy(&url)
            .unwrap()
    };
    let control = single(schema.clone());
    *fixture.probe.lock().unwrap() = Some(control.clone());
    let store = Store::from_pool(pool.clone()).with_billing_control(
        BillingControl::from_pools(
            control,
            single(schema.clone()),
            vec![
                "user-alice".into(),
                "user-bob".into(),
                "user-ui".into(),
                "organization:org-team".into(),
            ],
        )
        .with_payment_providers(providers),
    );
    let state = AppState {
        store: store.clone(),
        identity: Arc::new(Accounts),
        organizations_enabled: true,
        runtime: None,
        gateway: Arc::new(crate::gateway::Hub::default()),
    };
    let app = router(state, vec![]);
    assert_eq!(
        post_checkout(&app, "", None, CLOUD_OFFER).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        post_checkout(&app, "member", Some("organization:org-team"), CLOUD_OFFER)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        post_checkout(
            &app,
            "admin",
            Some("organization:org-team"),
            "persistent-standard-v1"
        )
        .await
        .1["error"],
        "workspace_scope_not_supported"
    );
    assert_eq!(
        post_checkout(&app, "alice", None, "unknown").await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        post_checkout(&app, "alice", None, CLOUD_OFFER).await.0,
        StatusCode::OK
    );
    assert_eq!(fixture.creates.load(Ordering::SeqCst), 0);
    let success = fixture.forms.lock().unwrap()[0]["success_url"].clone();
    let parsed = Url::parse(&success).unwrap();
    let ticket = parsed
        .query_pairs()
        .find(|(k, _)| k == "t")
        .unwrap()
        .1
        .into_owned();
    assert!(
        store
            .checkout_receipt(
                None,
                Some("cs_original"),
                chrono::Utc::now().timestamp_millis()
            )
            .await
            .is_none()
    );
    assert_eq!(fixture.receipt_reads.load(Ordering::SeqCst), 0);
    assert_eq!(
        store
            .checkout_receipt(
                Some(&ticket),
                Some("cs_original"),
                chrono::Utc::now().timestamp_millis()
            )
            .await
            .unwrap()
            .amount_cents,
        4000
    );
    assert!(
        store
            .checkout_receipt(
                Some(&ticket),
                Some("cs_foreign"),
                chrono::Utc::now().timestamp_millis()
            )
            .await
            .is_none()
    );
    let path = format!("/v1/billing/checkout/complete?t={ticket}&checkout_id=cs_original");
    let response = app
        .clone()
        .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.headers()["referrer-policy"], "no-referrer");
    let html = String::from_utf8(
        to_bytes(response.into_body(), 1024 * 1024)
            .await
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    assert!(html.contains("Payment confirmed") && html.contains("USD 40.00"));
    assert!(!html.contains("user-alice") && !html.contains("cus_original"));
    fixture.fail_create.store(true, Ordering::SeqCst);
    assert_eq!(
        post_checkout(&app, "bob", None, CLOUD_OFFER).await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    let reservation:i64=sqlx::query_scalar("SELECT count(*) FROM api_stripe_customers WHERE account_id='user-bob' AND customer_id IS NULL AND generation=0").fetch_one(&pool).await.unwrap();
    assert_eq!(reservation, 1);
    assert_eq!(
        post_checkout(&app, "bob", None, CLOUD_OFFER).await.0,
        StatusCode::OK
    );
    assert_eq!(fixture.keys.lock().unwrap().len(), 1);
    assert!(
        fixture
            .keys
            .lock()
            .unwrap()
            .contains_key("zuse-customer:user-bob")
    );
    // Complete the new purchase through the real signed canonical subscription event path.
    let now = chrono::Utc::now().timestamp_millis();
    assert_eq!(activate(&store, "sub-new").await["duplicate"], false);
    assert_eq!(
        post_checkout(&app, "alice", None, CLOUD_OFFER).await.1["error"],
        "machine_subscription_exists"
    );
    let old_id: String = sqlx::query_scalar(
        "SELECT customer_id FROM api_stripe_customers WHERE account_id='user-alice'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(old_id, "cus_original");
    let old_sub: String = sqlx::query_scalar(
        "SELECT provider_subscription_id FROM api_entitlements WHERE entitlement_id='ent-alice'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(old_sub, "sub-preserved");
    // 2026-12-24: one press of "Start Cloud now" charged $20 at once. An app
    // only gets a page to open, and only that page's button pays.
    sqlx::query("UPDATE api_entitlements SET provider_subscription_id='sub-week' WHERE account_id='user-alice' AND provider_subscription_id='sub-new'")
        .execute(&pool)
        .await
        .unwrap();
    let (status, answer) = post_checkout(&app, "alice", None, CLOUD_OFFER).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let link = Url::parse(answer["checkoutUrl"].as_str().unwrap()).unwrap();
    assert_eq!(link.path(), "/v1/billing/start-plan");
    let path = format!("{}?{}", link.path(), link.query().unwrap());
    let ticket = link.query_pairs().next().unwrap().1.into_owned();
    let open = || Request::builder().uri(&path).body(Body::empty()).unwrap();
    let (status, html) = page(&app, open()).await;
    assert_eq!(status, StatusCode::OK, "{html}");
    assert!(html.contains("Pay USD 20.00 now") && html.contains("already paid"));
    assert!(!html.contains("user-alice"));
    assert!(fixture.starts.lock().unwrap().is_empty());
    let press = |ticket: &str| {
        Request::builder()
            .method("POST")
            .uri("/v1/billing/start-plan")
            .header("content-type", "application/x-www-form-urlencoded")
            .body(Body::from(format!("t={ticket}")))
            .unwrap()
    };
    // Someone else's or a made-up ticket pays nothing.
    let receipt = signer().checkout("user-alice", CLOUD_OFFER, now).unwrap();
    for wrong in ["made-up", receipt.as_str()] {
        assert_eq!(page(&app, press(wrong)).await.0, StatusCode::UNAUTHORIZED);
    }
    assert!(fixture.starts.lock().unwrap().is_empty());
    let (_, html) = page(&app, press(&ticket)).await;
    assert!(html.contains("Nothing was charged") && html.contains("invoice.example.test"));
    let (_, html) = page(&app, press(&ticket)).await;
    assert!(html.contains("Payment received") && html.contains("USD 20.00"));
    // Started: neither the page nor its button does anything more.
    for request in [open(), press(&ticket)] {
        assert!(page(&app, request).await.1.contains("nothing to pay"));
    }
    assert_eq!(fixture.starts.lock().unwrap().len(), 2);
    sqlx::query("UPDATE api_entitlements SET provider_subscription_id='sub-new' WHERE account_id='user-alice' AND provider_subscription_id='sub-week'")
        .execute(&pool)
        .await
        .unwrap();
    // A reservation older than Stripe's idempotency window must finish remote discovery first.
    sqlx::query("INSERT INTO api_stripe_customers(account_id,created_at) VALUES('user-recovery',$1),('user-absent',$1),('user-ambiguous',$1)").bind(now-24*3600000).execute(&pool).await.unwrap();
    fixture.list_mode.store(1, Ordering::SeqCst);
    let creates = fixture.creates.load(Ordering::SeqCst);
    assert_eq!(
        stripe_customer(&pool, stripe.as_ref(), "user-recovery", now)
            .await
            .unwrap_err()
            .code,
        "billing_customer_reconciliation_required"
    );
    assert_eq!(fixture.creates.load(Ordering::SeqCst), creates);
    assert_eq!(
        stripe_customer(&pool, stripe.as_ref(), "user-recovery", now)
            .await
            .unwrap(),
        "cus_recovered"
    );
    assert_eq!(fixture.creates.load(Ordering::SeqCst), creates);
    fixture.list_mode.store(0, Ordering::SeqCst);
    assert_eq!(
        stripe_customer(&pool, stripe.as_ref(), "user-absent", now)
            .await
            .unwrap(),
        "cus_user-absent"
    );
    assert!(
        fixture
            .keys
            .lock()
            .unwrap()
            .contains_key("zuse-customer:user-absent:generation:1")
    );
    fixture.list_mode.store(2, Ordering::SeqCst);
    let creates = fixture.creates.load(Ordering::SeqCst);
    assert_eq!(
        stripe_customer(&pool, stripe.as_ref(), "user-ambiguous", now)
            .await
            .unwrap_err()
            .code,
        "billing_customer_reconciliation_required"
    );
    assert_eq!(fixture.creates.load(Ordering::SeqCst), creates);
    fixture.list_mode.store(0, Ordering::SeqCst);
    // A team that had a plan is told the first week is not for it.
    assert_eq!(
        post_checkout(
            &app,
            "admin",
            Some("organization:org-team"),
            plans::CLOUD_TRIAL_OFFER,
        )
        .await
        .1["error"],
        "cloud_trial_unavailable"
    );
    sqlx::query("DELETE FROM api_entitlements WHERE account_id='organization:org-team'")
        .execute(&pool)
        .await
        .unwrap();
    // 2026-12-28: Billing offered a new team "Start for $1" and refused the press.
    let (status, started) = post_checkout(
        &app,
        "admin",
        Some("organization:org-team"),
        plans::CLOUD_TRIAL_OFFER,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{started}");
    let form = fixture.forms.lock().unwrap().last().unwrap().clone();
    assert_eq!(form["client_reference_id"], "organization:org-team");
    assert_eq!(form["line_items[2][price]"], "price_first_week");
    assert_eq!(form["subscription_data[trial_period_days]"], "7");
    // Back from paying $1, the page says it is paid and nothing is left to do.
    let success = Url::parse(&form["success_url"]).unwrap();
    let ticket = success
        .query_pairs()
        .find(|(k, _)| k == "t")
        .unwrap()
        .1
        .into_owned();
    // Read the clock again: the ticket was issued after `now`.
    let read = chrono::Utc::now().timestamp_millis();
    assert!(store.checkout_was_first_week(&ticket, read));
    // Once: a team that had one is told so.
    sqlx::query("INSERT INTO api_cloud_trials VALUES('sub-team','organization:org-team',NULL,'ended',$1,$1)")
        .bind(now)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        post_checkout(
            &app,
            "admin",
            Some("organization:org-team"),
            plans::CLOUD_TRIAL_OFFER,
        )
        .await
        .1["error"],
        "cloud_trial_unavailable"
    );
    // A tagged link is credited with the trial, and with the plan only once
    // the plan itself is paid.
    fixture.starts.lock().unwrap().clear();
    sqlx::query("DELETE FROM api_cloud_billing_periods WHERE account_id='user-alice'")
        .execute(&pool)
        .await
        .unwrap();
    let read = chrono::Utc::now().timestamp_millis();
    let week = signer()
        .checkout("user-alice", plans::CLOUD_TRIAL_OFFER, read)
        .unwrap();
    let back = |source: &str, checkout: &str| {
        Request::builder()
            .uri(format!(
                "/v1/billing/checkout/complete?t={week}&checkout_id={checkout}"
            ))
            .header(
                "cookie",
                format!("zuse_campaign=source={source}&campaign=launch&at={read}"),
            )
            .body(Body::empty())
            .unwrap()
    };
    // The receipt shows before the table is there, too.
    assert_eq!(
        page(&app, back("early", "cs_original")).await.0,
        StatusCode::OK
    );
    sqlx::raw_sql(include_str!(
        "../../../../migrations/0127_signup_campaigns.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    for (source, checkout) in [
        ("unpaid", "cs_foreign"),
        ("google", "cs_original"),
        ("later", "cs_original"),
    ] {
        let (status, html) = page(&app, back(source, checkout)).await;
        assert_eq!(status, StatusCode::OK, "{html}");
    }
    let credited = async || -> Vec<(String, String, bool)> {
        sqlx::query_as(
            "SELECT account_id,source,first_paid_at IS NOT NULL FROM zuse_rust_signup_campaigns",
        )
        .fetch_all(&pool)
        .await
        .unwrap()
    };
    let google = |paid| vec![("user-alice".to_owned(), "google".to_owned(), paid)];
    assert_eq!(credited().await, google(false));
    let invoice = |id: &str, kind: &str, cents: i64| json!({"id":id,"type":kind,"data":{"object":{"amount_paid":cents,"parent":{"subscription_details":{"subscription":"sub-week"}}}}});
    deliver(&store, invoice("evt-dollar", "invoice.paid", 100)).await;
    assert_eq!(credited().await, google(false), "the $1 week is not a plan");
    fixture
        .starts
        .lock()
        .unwrap()
        .extend([HashMap::new(), HashMap::new()]);
    // Stripe says "active" while the first month's payment is still being tried.
    deliver(&store, invoice("evt-declined", "invoice.payment_failed", 0)).await;
    assert_eq!(credited().await, google(false));
    deliver(&store, invoice("evt-month", "invoice.paid", 2000)).await;
    assert_eq!(credited().await, google(true));
    assert!(fixture.probes.load(Ordering::SeqCst) >= 3);
    assert_eq!(
        fixture.held.load(Ordering::SeqCst),
        0,
        "billing held its control connection across a Stripe call"
    );
    if let Ok(path) = std::env::var("ZUSE_CLOUD_CHECKOUT_UI_FIXTURE_FILE") {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let api = tokio::spawn(axum::serve(listener, app).into_future());
        let file = std::path::Path::new(&path);
        std::fs::write(file, origin).unwrap();
        tokio::time::timeout(Duration::from_secs(900), async {
            let mut activated = false;
            while !file.with_extension("done").exists() {
                if !activated && file.with_extension("activate").exists() {
                    assert_eq!(activate(&store, "sub-ui").await["duplicate"], false);
                    activated = true;
                    std::fs::write(file.with_extension("activated"), "verified").unwrap();
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            assert!(
                activated,
                "UI acceptance must refresh after signed activation"
            );
        })
        .await
        .expect("Checkout UI acceptance timed out");
        assert!(
            fixture
                .forms
                .lock()
                .unwrap()
                .iter()
                .filter(|form| form["client_reference_id"] == "user-ui")
                .count()
                >= 2,
            "Native and browser must create real checkout sessions"
        );
        api.abort();
    }
    server.abort();
    pool.close().await;
    sqlx::raw_sql(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
}

#[tokio::test]
async fn polar_checkout_and_stripe_subscription_only_preserve_provider_parameters() {
    async fn polar(h: HeaderMap, Json(value): Json<Value>) -> Json<Value> {
        authorized(&h);
        assert_eq!(value["external_customer_id"], "organization:org-team");
        assert_eq!(value["products"], json!(["product_cloud"]));
        assert_eq!(value["allow_trial"], false);
        assert_eq!(value["metadata"]["offer_id"], CLOUD_OFFER);
        assert_eq!(
            value["success_url"],
            "https://api-rust.zuse.sh/complete?checkout_id={CHECKOUT_ID}"
        );
        Json(json!({"url":"https://polar.example.test/checkout"}))
    }
    async fn stripe(h: HeaderMap, Form(form): Form<HashMap<String, String>>) -> Json<Value> {
        authorized(&h);
        assert_eq!(form["line_items[0][price]"], "price_cloud");
        assert!(!form.contains_key("line_items[1][price]"));
        assert_eq!(form["automatic_tax[enabled]"], "false");
        assert_eq!(form["customer"], "cus_original");
        Json(json!({"url":"https://stripe.example.test/checkout"}))
    }
    async fn customer(h: HeaderMap) -> Json<Value> {
        authorized(&h);
        Json(json!({"id":"cus_original","metadata":{"account_id":"user-alice"}}))
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}/", listener.local_addr().unwrap());
    let server = tokio::spawn(
        axum::serve(
            listener,
            Router::new()
                .route("/checkouts/", post(polar))
                .route("/checkout/sessions", post(stripe))
                .route("/customers/cus_original", get(customer)),
        )
        .into_future(),
    );
    let http = || ProviderHttp {
        client: Client::new(),
        origin: Url::parse(&origin).unwrap(),
        secret: Zeroizing::new("fixture-key".into()),
    };
    let polar = PolarPortal {
        http: http(),
        events: None,
        checkout: Some(ProviderCheckout {
            trial_fee: None,
            offers: HashMap::from([(CLOUD_OFFER.into(), "product_cloud".into())]),
            overage: None,
            automatic_tax: true,
        }),
    };
    assert_eq!(
        polar
            .checkout(
                "organization:org-team",
                None,
                CLOUD_OFFER,
                "https://api-rust.zuse.sh/complete?checkout_id={CHECKOUT_ID}"
            )
            .await
            .unwrap(),
        "https://polar.example.test/checkout"
    );
    let stripe = StripePortal {
        meter_price: None,
        credit_price: None,
        http: http(),
        events: None,
        checkout: Some(ProviderCheckout {
            trial_fee: None,
            offers: HashMap::from([(CLOUD_OFFER.into(), "price_cloud".into())]),
            overage: None,
            automatic_tax: false,
        }),
        return_url: "https://api-rust.zuse.sh".into(),
        configuration: None,
    };
    assert_eq!(
        stripe
            .checkout(
                "user-alice",
                Some("cus_original"),
                CLOUD_OFFER,
                "https://api-rust.zuse.sh/complete?checkout_id={CHECKOUT_ID}"
            )
            .await
            .unwrap(),
        "https://stripe.example.test/checkout"
    );
    server.abort();
}
