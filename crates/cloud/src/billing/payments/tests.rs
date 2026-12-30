use super::*;
use axum::{
    Json, Router,
    extract::{Form, State},
    http::HeaderMap,
    routing::{get, post},
};
use std::sync::atomic::{AtomicUsize, Ordering};

#[test]
fn compute_export_customer_ownership_survives_adoption_without_accepting_conflicts() {
    let mut customer = json!({"id":"cus_original","metadata":{"brokeboy_customer":"owner","brokeboy_environment":"test"}});
    assert!(stripe_customer_owned(&customer, "owner", "cus_original"));
    assert!(!stripe_customer_owned(
        &customer,
        "other-owner",
        "cus_original"
    ));
    customer["metadata"]["account_id"] = json!("another-account");
    assert!(!stripe_customer_owned(&customer, "owner", "cus_original"));
    customer["metadata"]["account_id"] = json!("owner");
    customer["deleted"] = json!(true);
    assert!(!stripe_customer_owned(&customer, "owner", "cus_original"));
}
struct Fixture {
    owner: std::sync::Mutex<String>,
    sessions: AtomicUsize,
}
async fn customer(State(f): State<Arc<Fixture>>, headers: HeaderMap) -> Json<Value> {
    assert_eq!(headers["authorization"], "Bearer fixture-payment-key");
    assert_eq!(headers["stripe-version"], STRIPE_API_VERSION);
    Json(json!({"id":"cus_original","metadata":{"account_id":f.owner.lock().unwrap().clone()}}))
}
async fn portal(
    State(f): State<Arc<Fixture>>,
    headers: HeaderMap,
    Form(form): Form<HashMap<String, String>>,
) -> Json<Value> {
    assert_eq!(headers["authorization"], "Bearer fixture-payment-key");
    assert_eq!(headers["stripe-version"], STRIPE_API_VERSION);
    assert_eq!(form["customer"], "cus_original");
    assert_eq!(form["return_url"], "https://api-rust.zuse.sh");
    assert_eq!(form["configuration"], "bpc_original");
    f.sessions.fetch_add(1, Ordering::SeqCst);
    Json(json!({"customer":"cus_original","url":"https://billing.stripe.com/p/session/fixture"}))
}
#[tokio::test]
async fn stripe_portal_verifies_original_customer_before_any_session() {
    let fixture = Arc::new(Fixture {
        owner: std::sync::Mutex::new("owner".into()),
        sessions: AtomicUsize::new(0),
    });
    let app = Router::new()
        .route("/v1/customers/cus_original", get(customer))
        .route("/v1/billing_portal/sessions", post(portal))
        .with_state(fixture.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}/v1/", listener.local_addr().unwrap());
    let task = tokio::spawn(axum::serve(listener, app).into_future());
    let mut http =
        ProviderHttp::new("https://api.stripe.com/v1/", "fixture-payment-key".into()).unwrap();
    http.origin = Url::parse(&origin).unwrap();
    let stripe = StripePortal {
        meter_price: None,
        credit_price: None,
        checkout: None,
        events: None,
        http,
        return_url: "https://api-rust.zuse.sh".into(),
        configuration: Some("bpc_original".into()),
    };
    assert!(stripe.portal("owner", None).await.is_err());
    assert_eq!(fixture.sessions.load(Ordering::SeqCst), 0);
    assert!(
        stripe
            .portal("foreign", Some("cus_original"))
            .await
            .is_err()
    );
    assert_eq!(fixture.sessions.load(Ordering::SeqCst), 0);
    assert_eq!(
        stripe.portal("owner", Some("cus_original")).await.unwrap(),
        "https://billing.stripe.com/p/session/fixture"
    );
    assert_eq!(fixture.sessions.load(Ordering::SeqCst), 1);
    task.abort();
}

#[tokio::test]
async fn polar_portal_uses_original_external_owner_and_rejects_unsafe_links() {
    async fn session(Json(body): Json<Value>) -> Json<Value> {
        let owner = body["external_customer_id"].as_str().unwrap();
        assert_eq!(body.as_object().unwrap().len(), 1);
        Json(
            json!({"customer_portal_url":if owner=="organization:org-team" {"https://polar.sh/portal/fixture"}else{"http://unsafe.example.test/portal"}}),
        )
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}/v1/", listener.local_addr().unwrap());
    let task = tokio::spawn(
        axum::serve(
            listener,
            Router::new().route("/v1/customer-sessions/", post(session)),
        )
        .into_future(),
    );
    let polar = PolarPortal {
        checkout: None,
        events: None,
        http: ProviderHttp {
            client: Client::new(),
            origin: Url::parse(&origin).unwrap(),
            secret: Zeroizing::new("fixture-polar-token".into()),
        },
    };
    assert_eq!(
        polar.portal("organization:org-team", None).await.unwrap(),
        "https://polar.sh/portal/fixture"
    );
    assert!(polar.portal("user-other", None).await.is_err());
    task.abort();
}

type Calls = Arc<std::sync::Mutex<Vec<String>>>;
/// Answers from `reply` and records every request as "METHOD path?query body".
async fn provider_stub(
    reply: impl Fn(&str, &str) -> Value + Clone + Send + Sync + 'static,
) -> (Url, Calls, tokio::task::JoinHandle<()>) {
    let calls = Calls::default();
    let log = calls.clone();
    let app = Router::new().fallback(
        move |method: axum::http::Method, uri: axum::http::Uri, body: String| {
            let (log, reply) = (log.clone(), reply.clone());
            async move {
                let path = uri.path_and_query().unwrap().as_str().to_owned();
                log.lock()
                    .unwrap()
                    .push(format!("{method} {path} {body}").trim_end().to_owned());
                Json(reply(method.as_str(), &path))
            }
        },
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (origin, calls, task)
}
fn stub_http(origin: Url) -> ProviderHttp {
    ProviderHttp {
        client: Client::new(),
        origin,
        secret: Zeroizing::new("fixture-key".into()),
    }
}
fn changes(calls: &Calls) -> Vec<String> {
    calls
        .lock()
        .unwrap()
        .drain(..)
        .filter(|call| !call.starts_with("GET "))
        .collect()
}

#[tokio::test]
async fn deleting_an_account_ends_every_stripe_subscription_it_owns_and_no_other() {
    let (origin, calls, task) =
        provider_stub(
            |method, path| match (method, path.split('?').next().unwrap()) {
                ("GET", "/customers/cus_1") => {
                    json!({"id":"cus_1","metadata":{"account_id":"owner"}})
                }
                ("GET", "/customers/cus_gone") => json!({"id":"cus_gone","deleted":true}),
                ("GET", "/checkout/sessions") => {
                    json!({"data":[{"id":"cs_open"}],"has_more":false})
                }
                ("GET", "/subscriptions") if path.contains("starting_after=sub_old") => {
                    json!({"data":[{"id":"sub_live"}],"has_more":false})
                }
                ("GET", "/subscriptions") => json!({"data":[{"id":"sub_old"}],"has_more":true}),
                ("GET", "/subscriptions/sub_old") => {
                    json!({"id":"sub_old","customer":"cus_1","status":"canceled"})
                }
                ("GET", "/subscriptions/sub_live") => {
                    json!({"id":"sub_live","customer":"cus_1","status":"active"})
                }
                ("GET", "/subscriptions/sub_foreign") => {
                    json!({"id":"sub_foreign","customer":"cus_other","status":"active"})
                }
                ("DELETE", "/subscriptions/sub_live") => {
                    json!({"id":"sub_live","status":"canceled"})
                }
                _ => json!({"id":"cs_open"}),
            },
        )
        .await;
    let stripe = StripePortal {
        meter_price: None,
        credit_price: None,
        checkout: None,
        events: None,
        http: stub_http(origin),
        return_url: "https://api-rust.zuse.sh".into(),
        configuration: None,
    };
    let customers = ["cus_1".to_owned(), "cus_gone".to_owned()];
    stripe
        .cancel_subscriptions("owner", &customers, &["sub_live".into()])
        .await
        .unwrap();
    assert_eq!(
        changes(&calls),
        [
            "POST /checkout/sessions/cs_open/expire",
            "DELETE /subscriptions/sub_live invoice_now=true&prorate=false",
        ]
    );
    // Another person's customer or subscription is never touched.
    assert!(
        stripe
            .cancel_subscriptions("someone-else", &customers, &[])
            .await
            .is_err()
    );
    assert!(
        stripe
            .cancel_subscriptions("owner", &[], &["sub_foreign".into()])
            .await
            .is_err()
    );
    assert!(changes(&calls).is_empty());
    task.abort();
}

#[tokio::test]
async fn deleting_an_account_ends_its_polar_subscription_and_no_other() {
    let (origin, calls, task) =
        provider_stub(
            |method, path| match (method, path.split('?').next().unwrap()) {
                ("GET", "/subscriptions/") => {
                    assert!(path.contains("external_customer_id=owner"), "{path}");
                    json!({"items":[{"id":"live"}]})
                }
                ("GET", "/subscriptions/live") => {
                    json!({"id":"live","status":"active","customer":{"external_id":"owner"}})
                }
                ("GET", "/subscriptions/foreign") => {
                    json!({"id":"foreign","status":"active","customer":{"external_id":"other"}})
                }
                _ => json!({"id":"live","status":"canceled"}),
            },
        )
        .await;
    let polar = PolarPortal {
        checkout: None,
        events: None,
        http: stub_http(origin),
    };
    polar
        .cancel_subscriptions("owner", &[], &["live".into()])
        .await
        .unwrap();
    assert_eq!(changes(&calls), ["DELETE /subscriptions/live"]);
    assert!(
        polar
            .cancel_subscriptions("owner", &[], &["foreign".into()])
            .await
            .is_err()
    );
    assert!(changes(&calls).is_empty());
    task.abort();
}

fn stripe_stub(origin: Url) -> StripePortal {
    StripePortal {
        meter_price: None,
        credit_price: None,
        checkout: None,
        events: Some(events::EventConfig::fixture("whsec_fixture", "price_cloud")),
        http: stub_http(origin),
        return_url: "https://api-rust.zuse.sh".into(),
        configuration: None,
    }
}
fn first_week(status: &str) -> Value {
    json!({"id":"sub_week","status":status,"currency":"usd","trial_end":1_800_604_799,"pending_update":null,
        "customer":{"id":"cus_1","metadata":{"account_id":"owner"}},"metadata":{"account_id":"owner"},
        "items":{"data":[{"price":{"id":"price_cloud","currency":"usd","unit_amount":2000,"currency_options":{"inr":{"unit_amount":199_900}}},"current_period_start":1_800_604_800,"current_period_end":1_803_283_200}]}})
}

#[tokio::test]
async fn a_declined_plan_start_keeps_the_first_week_and_a_paid_one_says_what_was_paid() {
    let declined = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let answer = declined.clone();
    let (origin, calls, task) = provider_stub(move |method, _| {
        if method == "GET" {
            let mut week = first_week("trialing");
            week["currency"] = json!("inr");
            return week;
        }
        if answer.load(Ordering::SeqCst) {
            json!({"status":"trialing","pending_update":{"expires_at":1},"latest_invoice":{"hosted_invoice_url":"https://invoice.example.test/i/1"}})
        } else {
            json!({"status":"active","pending_update":null,"latest_invoice":{"amount_paid":2000,"currency":"usd"}})
        }
    })
    .await;
    let stripe = stripe_stub(origin);
    // The page names the price in the currency the person pays in.
    assert_eq!(
        stripe.plan_price("sub_week").await.unwrap(),
        (199_900, "inr".into())
    );
    assert!(changes(&calls).is_empty());
    assert_eq!(
        stripe.start_plan("sub_week", "key").await.unwrap(),
        PlanStart::Unpaid {
            pay_url: "https://invoice.example.test/i/1".into()
        }
    );
    // Only a paid start may end the week.
    assert_eq!(
        changes(&calls),
        [
            "POST /subscriptions/sub_week trial_end=now&proration_behavior=none&payment_behavior=pending_if_incomplete&expand%5B%5D=latest_invoice"
        ]
    );
    declined.store(false, Ordering::SeqCst);
    assert_eq!(
        stripe.start_plan("sub_week", "key").await.unwrap(),
        PlanStart::Paid {
            cents: 2000,
            currency: "usd".into()
        }
    );
    task.abort();
}

#[tokio::test]
async fn cancelling_stops_an_unpaid_first_month_and_never_a_later_one() {
    let (origin, calls, task) = provider_stub(|_, _| json!({"status":"canceled"})).await;
    let stripe = stripe_stub(origin);
    let read = |value: &Value| {
        stripe
            .events
            .as_ref()
            .unwrap()
            .stripe_subscription("sub_week", value)
            .unwrap()
    };
    // The first month starts a second after the week ends.
    let mut value = first_week("past_due");
    value["cancel_at_period_end"] = json!(true);
    let sub = read(&value);
    assert!(sub.canceling && sub.unpaid_start);
    stripe.drop_unpaid_start(&sub).await.unwrap();
    assert_eq!(
        changes(&calls),
        ["DELETE /subscriptions/sub_week invoice_now=false&prorate=false"]
    );
    // A later month can carry use the customer already had.
    value["trial_end"] = json!(1_797_926_400);
    assert!(!read(&value).unpaid_start);
    assert!(!read(&first_week("active")).unpaid_start);
    // A start that was declined during the week: the week itself stays.
    let mut value = first_week("trialing");
    assert!(!read(&value).unpaid_start);
    value["pending_update"] = json!({"expires_at":1});
    let sub = read(&value);
    assert!(sub.unpaid_start);
    stripe.drop_unpaid_start(&sub).await.unwrap();
    assert_eq!(
        changes(&calls),
        ["POST /subscriptions/sub_week trial_end=1803283200&proration_behavior=none"]
    );
    task.abort();
}
