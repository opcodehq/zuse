//! Cloud phones over the real schema with a fake Revyl: plan gates, limits, the phone
//! lifecycle, billing, admin controls, a workspace's own key and the worker sweep.
use super::*;
use crate::billing::{BillingControl, Subscription};
use axum::{
    Router,
    body::Bytes,
    extract::State as AxumState,
    http::{HeaderMap, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
};
use serde_json::json;
use sqlx::postgres::PgPoolOptions;
use zuse_protocol::cloud_billing::plans;

const DAY: i64 = 86_400_000;

#[derive(Default)]
struct Revyl {
    calls: Mutex<Vec<(String, String, String)>>,
    runs: Mutex<usize>,
}
impl Revyl {
    fn calls(&self, method: &str, path: &str) -> Vec<String> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, p, _)| m == method && p == path)
            .map(|(_, _, key)| key.clone())
            .collect()
    }
    fn stops(&self) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, p, _)| p.ends_with("/stop"))
            .count()
    }
}
async fn handle(
    AxumState(revyl): AxumState<Arc<Revyl>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    _body: Bytes,
) -> Response {
    let key = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or_default()
        .to_owned();
    if !matches!(key.as_str(), "zuse-key" | "own-key") {
        return (StatusCode::UNAUTHORIZED, r#"{"detail":"bad key"}"#).into_response();
    }
    let path = uri.path().to_owned();
    revyl
        .calls
        .lock()
        .unwrap()
        .push((method.to_string(), path.clone(), key));
    let reply = match (method.as_str(), path.as_str()) {
        ("GET", "/api/v1/execution/device-targets") => json!({"platforms":{
            "ios":{"available_models":["iPhone 16"],"compatible_runtimes":{"iPhone 16":["iOS 26.2"]}},
            "android":{"available_models":["Pixel 7"],"compatible_runtimes":{"Pixel 7":["Android 14"]}}}}),
        ("POST", "/api/v1/execution/start_device") => {
            let mut runs = revyl.runs.lock().unwrap();
            *runs += 1;
            json!({"workflow_run_id":format!("run-{runs}"),"session_id":format!("sess-{runs}")})
        }
        ("GET", p) if p.starts_with("/api/v1/execution/streaming/worker-connection/") => {
            json!({"status":"ready"})
        }
        ("GET", p) if p.ends_with("/health") => {
            json!({"device_connected":true,"screen_width":393,"screen_height":852})
        }
        ("GET", p) if p.ends_with("/screenshot") => {
            return b"\x89PNG-bytes".to_vec().into_response();
        }
        ("POST", p) if p.starts_with("/api/v1/execution/device-proxy/") => json!({"success":true}),
        ("POST", p) if p.ends_with("/stop") => json!({"status":"stopping"}),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    axum::Json(reply).into_response()
}

struct Fixture {
    phones: Arc<Phones>,
    revyl: Arc<Revyl>,
    pool: PgPool,
    now: i64,
}
async fn fixture() -> Fixture {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL")
        .expect("isolated localhost PostgreSQL required");
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("127.0.0.1" | "localhost" | "::1")
    ));
    let admin = PgPool::connect(&url).await.unwrap();
    let schema = format!("phones_{}", uuid::Uuid::new_v4().simple());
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
    let wakeups = include_str!("../../migrations/0043_work_wakeups.sql");
    let notify = &wakeups[..wakeups.find("END $body$;").unwrap() + "END $body$;".len()];
    for sql in [
        include_str!("../../migrations/0000_application.sql"),
        include_str!("../../migrations/0001_control_plane.sql"),
        include_str!("../../migrations/0005_lifecycle.sql"),
        include_str!("../../migrations/0012_provider_receipts.sql"),
        notify,
        include_str!("../../migrations/0054_machine_minute_plans.sql"),
        include_str!("../../migrations/0088_cloud_phones.sql"),
    ] {
        sqlx::raw_sql(sql).execute(&pool).await.unwrap();
    }
    let owners = ["organization:paid", "user-trial", "user-free"];
    for owner in owners {
        sqlx::query("INSERT INTO zuse_rust_control_owners VALUES('billing',$1,'rust',1,0)")
            .bind(owner)
            .execute(&pool)
            .await
            .unwrap();
    }
    let control = BillingControl::from_pool(pool.clone(), owners.map(String::from).to_vec());
    let now = chrono::Utc::now().timestamp_millis() / 1000 * 1000;
    for (owner, trialing) in [("organization:paid", false), ("user-trial", true)] {
        let sub = Subscription {
            owner: owner.into(),
            id: format!("sub-{owner}"),
            offer: plans::CLOUD_OFFER.into(),
            status: "active".into(),
            period_start: now - DAY,
            paid_through: now + 20 * DAY,
            customer: None,
            trialing,
            card_fingerprint: Some(format!("fp-{owner}")),
            canceling: false,
            unpaid_start: false,
            refunded: false,
        };
        let mut tx = pool.begin().await.unwrap();
        control
            .project_subscription(
                &mut tx,
                "stripe",
                &format!("evt-{owner}"),
                &sub,
                now - DAY,
                true,
            )
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
    let revyl = Arc::new(Revyl::default());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().fallback(handle).with_state(revyl.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let phones = Phones::new(
        pool.clone(),
        &base,
        Some(Client::new(&base, "zuse-key")),
        Some(MasterKey::parse("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA").unwrap()),
        2,
        10,
    )
    .polling(Duration::from_millis(5));
    Fixture {
        phones: Arc::new(phones),
        revyl,
        pool,
        now,
    }
}
fn caller(owner: &str, admin: bool) -> Caller {
    Caller {
        owner: owner.into(),
        actor: "user-1".into(),
        workspace: None,
        can_manage: admin,
    }
}
fn iphone() -> StartPhone {
    StartPhone {
        chat_id: "chat-1".into(),
        platform: "ios".into(),
        model: "iPhone 16".into(),
        os_version: "iOS 26.2".into(),
    }
}
async fn running(f: &Fixture, caller: &Caller, id: &str) -> CloudPhone {
    for _ in 0..400 {
        let phone = f.phones.get(caller, id).await.unwrap();
        if phone.state != PhoneState::Starting {
            return phone;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("phone never left starting");
}
async fn ledger(pool: &PgPool, owner: &str, kind: &str) -> i64 {
    sqlx::query_scalar("SELECT COALESCE(SUM(amount_micros),0)::bigint FROM api_cloud_billing_ledger WHERE account_id=$1 AND kind=$2")
        .bind(owner)
        .bind(kind)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn paid_workspaces_run_billed_phones_within_their_limits() {
    let f = fixture().await;
    let paid = caller("organization:paid", false);
    for owner in ["user-trial", "user-free"] {
        let error = f
            .phones
            .start(&caller(owner, true), iphone(), f.now)
            .await
            .unwrap_err();
        assert!(
            matches!(
                error.code,
                "cloud_phones_plan_required" | "cloud_entitlement_required"
            ),
            "{owner}: {}",
            error.code
        );
    }
    let settings = f.phones.settings(&paid, f.now).await.unwrap();
    assert!(settings.available && settings.enabled && !settings.can_manage);
    assert_eq!(settings.billing, PhoneBilling::Credits);
    assert_eq!(settings.rate_micros_per_minute, 90_000);
    let unknown = StartPhone {
        model: "iPhone 99".into(),
        ..iphone()
    };
    assert_eq!(
        f.phones
            .start(&paid, unknown, f.now)
            .await
            .unwrap_err()
            .code,
        "cloud_phone_target_unknown"
    );

    let started = f.phones.start(&paid, iphone(), f.now).await.unwrap();
    assert_eq!(started.state, PhoneState::Starting);
    let phone = running(&f, &paid, &started.phone_id).await;
    assert_eq!(phone.state, PhoneState::Running);
    assert_eq!(
        (phone.screen_width, phone.screen_height),
        (Some(393), Some(852))
    );
    assert!(f.revyl.calls("POST", "/api/v1/execution/start_device") == ["zuse-key"]);
    // Another workspace cannot see or drive it.
    let other = caller("user-trial", true);
    assert_eq!(
        f.phones
            .get(&other, &phone.phone_id)
            .await
            .unwrap_err()
            .code,
        "cloud_phone_not_found"
    );
    assert_eq!(
        f.phones.screenshot(&paid, &phone.phone_id).await.unwrap(),
        b"\x89PNG-bytes"
    );
    f.phones
        .act(&paid, &phone.phone_id, "tap", json!({"x":10,"y":20}))
        .await
        .unwrap();
    assert_eq!(
        f.phones
            .act(&paid, &phone.phone_id, "device_logs", Value::Null)
            .await
            .unwrap_err()
            .code,
        "cloud_phone_action_invalid"
    );

    // Two phones at once per workspace.
    let second = f.phones.start(&paid, iphone(), f.now).await.unwrap();
    assert_eq!(
        f.phones
            .start(&paid, iphone(), f.now)
            .await
            .unwrap_err()
            .code,
        "cloud_phones_limit"
    );
    running(&f, &paid, &second.phone_id).await;

    let stopped = f
        .phones
        .stop(
            &paid,
            &phone.phone_id,
            chrono::Utc::now().timestamp_millis(),
        )
        .await
        .unwrap();
    assert_eq!(stopped.state, PhoneState::Stopped);
    assert_eq!(
        f.revyl
            .calls("POST", "/api/v1/execution/device/sessions/sess-1/stop")
            .len(),
        1
    );
    // Under a minute bills one minute of phone time, once.
    assert_eq!(
        ledger(&f.pool, "organization:paid", "phone-time").await,
        90_000
    );
    assert_eq!(
        ledger(&f.pool, "organization:paid", "provider-cost").await,
        75_000
    );
    f.phones.sweep_once(f.now).await.unwrap();
    assert_eq!(
        ledger(&f.pool, "organization:paid", "phone-time").await,
        90_000
    );
    assert_eq!(
        f.phones
            .screenshot(&paid, &phone.phone_id)
            .await
            .unwrap_err()
            .code,
        "cloud_phone_not_found"
    );

    // The worker stops a phone at the session limit and bills the hour.
    let later = f.now + MAX_SESSION_MS + 1;
    assert!(f.phones.sweep_once(later).await.unwrap());
    let expired = f.phones.get(&paid, &second.phone_id).await.unwrap();
    assert_eq!(expired.state, PhoneState::Stopped);
    assert_eq!(
        expired.error.as_deref(),
        Some("Cloud phones stop after 60 minutes")
    );
    assert!(ledger(&f.pool, "organization:paid", "phone-time").await >= 90_000 + 60 * 90_000);
    assert_eq!(f.revyl.stops(), 2);
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn admins_turn_phones_off_and_connect_their_own_revyl_account() {
    let f = fixture().await;
    let member = caller("organization:paid", false);
    let admin = caller("organization:paid", true);
    assert_eq!(
        f.phones
            .update(&member, false, f.now)
            .await
            .unwrap_err()
            .code,
        "cloud_phones_admin_required"
    );
    let started = f.phones.start(&member, iphone(), f.now).await.unwrap();
    running(&f, &member, &started.phone_id).await;
    // Turning phones off stops running ones and refuses new ones.
    f.phones.update(&admin, false, f.now).await.unwrap();
    assert_eq!(
        f.phones
            .get(&member, &started.phone_id)
            .await
            .unwrap()
            .state,
        PhoneState::Stopped
    );
    assert_eq!(
        f.phones
            .start(&member, iphone(), f.now)
            .await
            .unwrap_err()
            .code,
        "cloud_phones_disabled"
    );
    f.phones.update(&admin, true, f.now).await.unwrap();

    assert_eq!(
        f.phones
            .connect_key(&admin, "wrong", f.now)
            .await
            .unwrap_err()
            .code,
        "cloud_phones_key_rejected"
    );
    f.phones
        .connect_key(&admin, "own-key", f.now)
        .await
        .unwrap();
    let settings = f.phones.settings(&member, f.now).await.unwrap();
    assert_eq!(settings.billing, PhoneBilling::OwnKey);
    assert_eq!(settings.own_key_hint.as_deref(), Some("…-key"));
    let sealed: String = sqlx::query_scalar("SELECT sealed_key FROM zuse_cloud_phone_settings")
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert!(!sealed.contains("own-key"));

    let before = ledger(&f.pool, "organization:paid", "phone-time").await;
    let own = f.phones.start(&member, iphone(), f.now).await.unwrap();
    assert_eq!(own.billing, PhoneBilling::OwnKey);
    running(&f, &member, &own.phone_id).await;
    assert_eq!(
        f.revyl
            .calls("POST", "/api/v1/execution/start_device")
            .last()
            .map(String::as_str),
        Some("own-key")
    );
    // Disconnecting stops phones billed to that account; they never bill Zuse credit.
    f.phones
        .disconnect_key(&admin, chrono::Utc::now().timestamp_millis())
        .await
        .unwrap();
    assert_eq!(
        f.phones.get(&member, &own.phone_id).await.unwrap().state,
        PhoneState::Stopped
    );
    assert_eq!(
        ledger(&f.pool, "organization:paid", "phone-time").await,
        before
    );
    assert_eq!(
        f.phones.settings(&member, f.now).await.unwrap().billing,
        PhoneBilling::Credits
    );
}
