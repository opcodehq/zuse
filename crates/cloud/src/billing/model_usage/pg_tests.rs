//! Credit-model usage over the real schema: one pool with machine minutes,
//! pay as you go through the overage export, and refusal at the cap.
use super::*;
use crate::billing::{BillingControl, Subscription, native::ModelReservation};
use crate::store::Store;
use sqlx::{PgPool, postgres::PgPoolOptions};
use zuse_protocol::cloud_billing::plans as protocol_plans;

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;
const CLOUD: &str = "user-cloud";
const COMP: &str = "user-comp";

async fn database() -> PgPool {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL")
        .expect("isolated localhost PostgreSQL required");
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("127.0.0.1" | "localhost" | "::1")
    ));
    let admin = PgPool::connect(&url).await.unwrap();
    let schema = format!("model_usage_{}", uuid::Uuid::new_v4().simple());
    sqlx::raw_sql(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let mut scoped = reqwest::Url::parse(&url).unwrap();
    scoped
        .query_pairs_mut()
        .append_pair("options", &format!("-csearch_path={schema}"));
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .connect(scoped.as_str())
        .await
        .unwrap();
    let wakeups = include_str!("../../../migrations/0043_work_wakeups.sql");
    let notify = &wakeups[..wakeups.find("END $body$;").unwrap() + "END $body$;".len()];
    for sql in [
        include_str!("../../../migrations/0000_application.sql"),
        include_str!("../../../migrations/0001_control_plane.sql"),
        include_str!("../../../migrations/0005_lifecycle.sql"),
        include_str!("../../../migrations/0012_provider_receipts.sql"),
        notify,
        include_str!("../../../migrations/0054_machine_minute_plans.sql"),
        include_str!("../../../migrations/0078_member_minute_limits.sql"),
        include_str!("../../../migrations/0107_model_usage.sql"),
    ] {
        sqlx::raw_sql(sql).execute(&pool).await.unwrap();
    }
    pool
}
async fn subscribe(control: &BillingControl, owner: &str, start: i64) {
    let sub = Subscription {
        owner: owner.into(),
        id: format!("sub-{owner}"),
        offer: protocol_plans::CLOUD_OFFER.into(),
        status: "active".into(),
        period_start: start,
        paid_through: start + 30 * DAY,
        customer: None,
        trialing: false,
        card_fingerprint: Some(format!("fp-{owner}")),
        canceling: false,
        unpaid_start: false,
        refunded: false,
    };
    let mut tx = control.pool.begin().await.unwrap();
    control
        .project_subscription(
            &mut tx,
            "stripe",
            &format!("evt-{owner}"),
            &sub,
            start,
            true,
        )
        .await
        .unwrap();
    tx.commit().await.unwrap();
}
async fn period(pool: &PgPool, owner: &str) -> Value {
    sqlx::query_scalar("SELECT to_jsonb(p) FROM api_cloud_billing_periods p WHERE account_id=$1 ORDER BY period_start DESC LIMIT 1")
        .bind(owner)
        .fetch_one(pool)
        .await
        .unwrap()
}
async fn ledger(pool: &PgPool, owner: &str, kind: &str) -> i64 {
    sqlx::query_scalar("SELECT COALESCE(SUM(amount_micros),0)::bigint FROM api_cloud_billing_ledger WHERE account_id=$1 AND kind=$2")
        .bind(owner)
        .bind(kind)
        .fetch_one(pool)
        .await
        .unwrap()
}
async fn exported_cents(pool: &PgPool, owner: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT COALESCE(SUM(amount_cents),0)::bigint FROM api_cloud_billing_outbox WHERE account_id=$1",
    )
    .bind(owner)
    .fetch_one(pool)
    .await
    .unwrap()
}
fn request(id: &str, estimate: i64) -> ModelReservation {
    member_request(id, estimate, None)
}
fn member_request(id: &str, estimate: i64, member: Option<&str>) -> ModelReservation {
    ModelReservation {
        request_id: format!("inference:{id}"),
        chat_id: "chat-1".into(),
        model: "managed/fixture/model".into(),
        estimate_micros: estimate,
        member: member.map(str::to_owned),
    }
}
async fn refused(store: &Store, owner: &str, id: &str, estimate: i64, now: i64) -> String {
    store
        .reserve_hosted_model(owner, &request(id, estimate), now)
        .await
        .unwrap_err()
        .code
        .to_string()
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn model_usage_shares_the_plan_allowance_and_stops_at_the_cap() {
    let pool = database().await;
    for owner in [CLOUD, COMP] {
        sqlx::query("INSERT INTO zuse_rust_control_owners VALUES('billing',$1,'rust',1,0)")
            .bind(owner)
            .execute(&pool)
            .await
            .unwrap();
    }
    let control = BillingControl::from_pool(pool.clone(), vec![CLOUD.into(), COMP.into()])
        .with_model_usage_rate(DEFAULT_RATE);
    let store = Store::from_pool(pool.clone()).with_billing_control(control.clone());
    let now = chrono::Utc::now().timestamp_millis();
    subscribe(&control, CLOUD, now - DAY).await;
    let p = period(&pool, CLOUD).await;
    assert_eq!(p["plan_id"], "cloud");
    let included = p["included_provider_cost_micros"].as_i64().unwrap();
    let cap = p["overage_cap_micros"].as_i64().unwrap();
    assert!(cap > 0);

    // Unknown requests were never held.
    assert!(
        !store
            .try_release_hosted_model(CLOUD, "inference:missing")
            .await
            .unwrap()
    );

    // A request inside the allowance: held, then charged at list price.
    let first = request("first", 1_000_000);
    store
        .reserve_hosted_model(CLOUD, &first, now)
        .await
        .unwrap();
    store
        .reserve_hosted_model(CLOUD, &first, now)
        .await
        .unwrap();
    store
        .settle_hosted_model(CLOUD, &first.request_id, 800_000)
        .await
        .unwrap();
    store
        .settle_hosted_model(CLOUD, &first.request_id, 800_000)
        .await
        .unwrap();
    assert_eq!(
        store
            .settle_hosted_model(CLOUD, &first.request_id, 1)
            .await
            .unwrap_err()
            .code,
        "billing_idempotency_conflict"
    );
    assert_eq!(
        store
            .release_hosted_model(CLOUD, &first.request_id)
            .await
            .unwrap_err()
            .code,
        "model_already_charged"
    );
    assert_eq!(ledger(&pool, CLOUD, MODEL_USAGE).await, 800_000);
    assert_eq!(ledger(&pool, CLOUD, "provider-cost").await, 800_000);
    assert_eq!(ledger(&pool, CLOUD, "included-allowance").await, 800_000);
    let mut conn = pool.acquire().await.unwrap();
    let (used, _) = plans::usage_totals(&mut conn, p["period_id"].as_str().unwrap())
        .await
        .unwrap();
    drop(conn);
    assert_eq!(used, 800_000);
    // The summary splits the one shared balance.
    let plan = store
        .billing_summary(CLOUD, now)
        .await
        .unwrap()
        .plan
        .unwrap();
    assert_eq!(
        (plan.machine_usage_micros, plan.model_usage_micros),
        (0, 800_000)
    );
    assert_eq!(exported_cents(&pool, CLOUD).await, 0);

    // Past the allowance the rest is pay as you go, exported in cents.
    let big = request("big", included);
    store.reserve_hosted_model(CLOUD, &big, now).await.unwrap();
    store
        .settle_hosted_model(CLOUD, &big.request_id, included - 500_000)
        .await
        .unwrap();
    let used = 800_000 + included - 500_000;
    assert_eq!(ledger(&pool, CLOUD, "overage-charge").await, 300_000);
    assert_eq!(exported_cents(&pool, CLOUD).await, 30);

    // Holds count against the cap until they settle or are released.
    let room = included + cap - used;
    assert_eq!(
        refused(&store, CLOUD, "too-big", room + 1, now).await,
        CAP_REACHED
    );
    let last = request("last", room);
    store.reserve_hosted_model(CLOUD, &last, now).await.unwrap();
    assert_eq!(
        refused(&store, CLOUD, "one-more", 1, now).await,
        CAP_REACHED
    );
    assert!(
        store
            .try_release_hosted_model(CLOUD, &last.request_id)
            .await
            .unwrap()
    );
    store
        .release_hosted_model(CLOUD, &last.request_id)
        .await
        .unwrap();
    let again = request("again", room);
    store
        .reserve_hosted_model(CLOUD, &again, now)
        .await
        .unwrap();

    // Reaching the cap holds the whole pool: machines pause and models refuse.
    store
        .settle_hosted_model(CLOUD, &again.request_id, room)
        .await
        .unwrap();
    assert_eq!(period(&pool, CLOUD).await["usage_hold"], true);
    assert_eq!(
        refused(&store, CLOUD, "after-cap", 1, now).await,
        CAP_REACHED
    );
    let mut tx = pool.begin().await.unwrap();
    assert_eq!(
        crate::billing::require_capacity(&mut tx, CLOUD, now)
            .await
            .unwrap_err()
            .code,
        "cloud_usage_hold"
    );
    tx.rollback().await.unwrap();
    assert_eq!(exported_cents(&pool, CLOUD).await, (cap + 5_000) / 10_000);

    // A comped period draws on its allowance but never exports a charge.
    subscribe(&control, COMP, now - DAY).await;
    sqlx::query("UPDATE api_cloud_billing_periods SET billing_provider='manual',status='manual' WHERE account_id=$1")
        .bind(COMP)
        .execute(&pool)
        .await
        .unwrap();
    let comp = request("comp", included + 1_000_000);
    store.reserve_hosted_model(COMP, &comp, now).await.unwrap();
    store
        .settle_hosted_model(COMP, &comp.request_id, included + 1_000_000)
        .await
        .unwrap();
    assert_eq!(ledger(&pool, COMP, MODEL_USAGE).await, included + 1_000_000);
    assert_eq!(exported_cents(&pool, COMP).await, 0);

    // A hold whose window closed is released, never charged.
    let late = request("late", 1_000);
    control
        .reserve_model_usage(COMP, &late, now - 2 * HOUR)
        .await
        .unwrap();
    assert_eq!(
        control
            .settle_model_usage(COMP, &late.request_id, 1_000, now)
            .await
            .unwrap_err()
            .code,
        "model_billing_window_closed"
    );
    store
        .release_hosted_model(COMP, &late.request_id)
        .await
        .unwrap();
    let state: String = sqlx::query_scalar(
        "SELECT state FROM api_cloud_model_usage WHERE account_id=$1 AND request_id=$2",
    )
    .bind(COMP)
    .bind(&late.request_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(state, "released");

    // No paid period, no credit models.
    assert_eq!(
        control
            .reserve_model_usage(CLOUD, &request("future", 1), now + 400 * DAY)
            .await
            .unwrap_err()
            .code,
        "cloud_billing_period_missing"
    );
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_credited_request_gives_its_charge_back_once() {
    let pool = database().await;
    sqlx::query("INSERT INTO zuse_rust_control_owners VALUES('billing',$1,'rust',1,0)")
        .bind(CLOUD)
        .execute(&pool)
        .await
        .unwrap();
    let control = BillingControl::from_pool(pool.clone(), vec![CLOUD.into()])
        .with_model_usage_rate(DEFAULT_RATE);
    let now = chrono::Utc::now().timestamp_millis();
    subscribe(&control, CLOUD, now - DAY).await;
    let period_id = period(&pool, CLOUD).await["period_id"]
        .as_str()
        .unwrap()
        .to_owned();
    for (id, cost) in [("mistake", 700_000), ("wanted", 200_000)] {
        let one = request(id, 1_000_000);
        control.reserve_model_usage(CLOUD, &one, now).await.unwrap();
        control
            .settle_model_usage(CLOUD, &one.request_id, cost, now)
            .await
            .unwrap();
    }
    let used = async || {
        let mut conn = pool.acquire().await.unwrap();
        plans::usage_totals(&mut conn, &period_id).await.unwrap().0
    };
    let credit = async |requests: &[String], apply| {
        control
            .credit_model_usage(CLOUD, "give-back", "test-credit", requests, apply, now)
            .await
    };
    let mistake = ["inference:mistake".to_owned()];

    // The plan shows the amount and writes nothing.
    let planned = credit(&mistake, false).await.unwrap();
    assert_eq!((planned.applied, planned.credit_micros), (false, 700_000));
    assert_eq!(used().await, 900_000);
    assert_eq!(ledger(&pool, CLOUD, "included-allowance").await, 900_000);

    // One unknown request refuses the whole run.
    let unknown = [mistake[0].clone(), "inference:missing".to_owned()];
    assert_eq!(
        credit(&unknown, true).await.unwrap_err().code,
        "billing_credit_entry_not_found"
    );
    assert_eq!(used().await, 900_000);

    // Applied: the charge is back in the allowance, our own cost stays.
    assert!(credit(&mistake, true).await.unwrap().applied);
    assert_eq!(used().await, 200_000);
    assert_eq!(ledger(&pool, CLOUD, MODEL_USAGE).await, 200_000);
    assert_eq!(ledger(&pool, CLOUD, "included-allowance").await, 200_000);
    assert_eq!(ledger(&pool, CLOUD, "provider-cost").await, 900_000);

    // Never twice, and a late repeat of the settlement charges nothing.
    assert_eq!(
        credit(&mistake, true).await.unwrap_err().code,
        "billing_credit_entry_already_corrected"
    );
    control
        .settle_model_usage(CLOUD, &mistake[0], 700_000, now)
        .await
        .unwrap();
    assert_eq!(used().await, 200_000);
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_member_limit_caps_that_members_model_spend() {
    const ORG: &str = "organization:acme";
    let pool = database().await;
    sqlx::query("INSERT INTO zuse_rust_control_owners VALUES('billing',$1,'rust',1,0)")
        .bind(ORG)
        .execute(&pool)
        .await
        .unwrap();
    let control = BillingControl::from_pool(pool.clone(), vec![ORG.into()])
        .with_model_usage_rate(DEFAULT_RATE);
    let store = Store::from_pool(pool.clone()).with_billing_control(control.clone());
    let now = chrono::Utc::now().timestamp_millis();
    subscribe(&control, ORG, now - DAY).await;
    // $1 of the shared pool, in machine minutes at the period's rate.
    let dollar = plans::catalog_rate(plans::CATALOG_VERSION).credit_machine_minutes(1_000_000);
    control
        .set_member_limits(
            ORG,
            "om_owner",
            &zuse_protocol::cloud_billing::MemberLimitsUpdate {
                expected_revision: 0,
                default_machine_minutes: Some(dollar),
                overrides: vec![],
            },
            now,
        )
        .await
        .unwrap();
    let ada = member_request("ada-1", 1_200_000, Some("om_ada"));
    store.reserve_hosted_model(ORG, &ada, now).await.unwrap();
    store
        .settle_hosted_model(ORG, &ada.request_id, 1_000_000)
        .await
        .unwrap();
    let (used, held): (i64, bool) = sqlx::query_as(
        "SELECT used_micros,held FROM api_cloud_member_usage WHERE account_id=$1 AND membership_id='om_ada'",
    )
    .bind(ORG)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((used, held), (1_000_000, true));
    assert_eq!(
        store
            .reserve_hosted_model(ORG, &member_request("ada-2", 1, Some("om_ada")), now)
            .await
            .unwrap_err()
            .code,
        "cloud_member_limit_reached"
    );
    // Other members keep using the workspace pool.
    store
        .reserve_hosted_model(ORG, &member_request("bo-1", 1, Some("om_bo")), now)
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn model_usage_debits_the_money_allowance_of_either_machine_rate() {
    // New periods are on the current machine rate; periods that started on
    // the original rate keep it. Model usage debits the same money from both;
    // only the machine minutes that money stands for differ.
    const CURRENT: &str = "user-current-rate";
    const ORIGINAL: &str = "user-original-rate";
    let pool = database().await;
    for owner in [CURRENT, ORIGINAL] {
        sqlx::query("INSERT INTO zuse_rust_control_owners VALUES('billing',$1,'rust',1,0)")
            .bind(owner)
            .execute(&pool)
            .await
            .unwrap();
    }
    let control = BillingControl::from_pool(pool.clone(), vec![CURRENT.into(), ORIGINAL.into()])
        .with_model_usage_rate(DEFAULT_RATE);
    let store = Store::from_pool(pool.clone()).with_billing_control(control.clone());
    let now = chrono::Utc::now().timestamp_millis();
    for owner in [CURRENT, ORIGINAL] {
        subscribe(&control, owner, now - DAY).await;
    }
    sqlx::query(
        "UPDATE api_cloud_billing_periods SET price_catalog_version=$2 WHERE account_id=$1",
    )
    .bind(ORIGINAL)
    .bind(plans::LEGACY_CATALOG_VERSION)
    .execute(&pool)
    .await
    .unwrap();
    for (owner, version) in [
        (CURRENT, plans::CATALOG_VERSION),
        (ORIGINAL, plans::LEGACY_CATALOG_VERSION),
    ] {
        let p = period(&pool, owner).await;
        assert_eq!(p["price_catalog_version"], version);
        let included = p["included_provider_cost_micros"].as_i64().unwrap();
        // The same request id in two accounts: each account's own charge.
        let spend = request("spend", 2_000_000);
        store
            .reserve_hosted_model(owner, &spend, now)
            .await
            .unwrap();
        store
            .settle_hosted_model(owner, &spend.request_id, 2_000_000)
            .await
            .unwrap();
        assert_eq!(
            ledger(&pool, owner, MODEL_USAGE).await,
            2_000_000,
            "{owner}"
        );
        assert_eq!(
            ledger(&pool, owner, "included-allowance").await,
            2_000_000,
            "{owner}"
        );
        assert_eq!(exported_cents(&pool, owner).await, 0, "{owner}");
        let plan = store
            .billing_summary(owner, now)
            .await
            .unwrap()
            .plan
            .unwrap();
        assert_eq!(plan.model_usage_micros, 2_000_000, "{owner}");
        let rate = plans::period_rate(&p);
        assert_eq!(
            plan.used_machine_minutes,
            rate.credit_machine_minutes(2_000_000),
            "{owner}"
        );
        assert_eq!(
            plan.remaining_machine_minutes,
            rate.credit_machine_minutes(included) - rate.credit_machine_minutes(2_000_000),
            "{owner}"
        );
    }
    let current = plans::catalog_rate(plans::CATALOG_VERSION).credit_machine_minutes(2_000_000);
    let original =
        plans::catalog_rate(plans::LEGACY_CATALOG_VERSION).credit_machine_minutes(2_000_000);
    assert_ne!(current, original);
}
