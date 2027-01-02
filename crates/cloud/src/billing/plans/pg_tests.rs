//! Machine-minute plans over the real schema: trial, abuse limits, metering,
//! pay as you go up to the cap, holds and plan changes.
use super::*;
use crate::billing::{
    BillingControl, Subscription,
    settlement::{UsageIdentity, settle_segment},
};
use crate::store::Store;
use serde_json::json;
use sqlx::{PgPool, postgres::PgPoolOptions};
use zuse_protocol::cloud_billing::{BillingCapRequest, plans::names_infrastructure};

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;
const GIB: u64 = 1 << 30;
const ACCOUNTS: [&str; 6] = [
    "user-trial",
    "user-copycat",
    "user-early",
    "user-cancel",
    "user-cloud",
    "user-max",
];

struct Db {
    admin: PgPool,
    pool: PgPool,
    schema: String,
}
async fn database() -> Db {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL")
        .expect("isolated localhost PostgreSQL required");
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("127.0.0.1" | "localhost" | "::1")
    ));
    let admin = PgPool::connect(&url).await.unwrap();
    let schema = format!("plans_{}", uuid::Uuid::new_v4().simple());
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
    ] {
        sqlx::raw_sql(sql).execute(&pool).await.unwrap();
    }
    Db {
        admin,
        pool,
        schema,
    }
}
fn sub(owner: &str, id: &str, offer: &str, trialing: bool, start: i64, end: i64) -> Subscription {
    Subscription {
        owner: owner.into(),
        id: id.into(),
        offer: offer.into(),
        status: "active".into(),
        period_start: start,
        paid_through: end,
        customer: None,
        trialing,
        card_fingerprint: Some(format!("fp-{owner}")),
        canceling: false,
        unpaid_start: false,
        refunded: false,
    }
}
async fn project(control: &BillingControl, sub: &Subscription, now: i64) {
    let mut tx = control.pool.begin().await.unwrap();
    control
        .project_subscription(
            &mut tx,
            "stripe",
            &format!("evt-{}-{now}-{}", sub.id, sub.status),
            sub,
            now,
            true,
        )
        .await
        .unwrap();
    tx.commit().await.unwrap();
}
async fn period(pool: &PgPool, owner: &str, at: i64) -> Value {
    sqlx::query_scalar("SELECT to_jsonb(p) FROM api_cloud_billing_periods p WHERE account_id=$1 AND period_start<=$2 AND period_end>$2 ORDER BY period_start DESC LIMIT 1")
        .bind(owner)
        .bind(at)
        .fetch_one(pool)
        .await
        .unwrap()
}
/// One settled usage segment: `awake` running time on a machine of `memory`
/// bytes that cost the provider `cost`.
async fn settle(
    pool: &PgPool,
    owner: &str,
    entry: &str,
    at: i64,
    awake: Option<i64>,
    cost: i64,
    memory: u64,
) {
    let p = period(pool, owner, at).await;
    let resource = json!({"accountId":owner,"kind":"workspace","id":format!("ws-{owner}"),"createdAt":0,"config":{}});
    let mut tx = pool.begin().await.unwrap();
    settle_segment(
        &mut tx,
        &resource,
        UsageIdentity {
            provider: "boxd",
            entry,
            event: entry,
            execution: entry,
            machine: None,
            awake_ms: awake,
            excluded: None,
        },
        &p,
        at - HOUR,
        at,
        cost,
        4,
        memory,
        at,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}
async fn capacity(pool: &PgPool, owner: &str, at: i64) -> Result<(), String> {
    let mut tx = pool.begin().await.unwrap();
    let result = crate::billing::require_capacity(&mut tx, owner, at)
        .await
        .map_err(|e| e.code.to_string());
    tx.rollback().await.unwrap();
    result
}
async fn trial_state(pool: &PgPool, id: &str) -> String {
    sqlx::query_scalar("SELECT state FROM api_cloud_trials WHERE subscription_id=$1")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn machine_minute_plans_trials_metering_and_holds() {
    let db = database().await;
    let pool = db.pool.clone();
    for owner in ACCOUNTS {
        sqlx::query("INSERT INTO zuse_rust_control_owners VALUES('billing',$1,'rust',1,0)")
            .bind(owner)
            .execute(&pool)
            .await
            .unwrap();
    }
    let control = BillingControl::from_pool(pool.clone(), ACCOUNTS.map(String::from).to_vec());
    let store = Store::from_pool(pool.clone()).with_billing_control(control.clone());
    let t0 = chrono::Utc::now().timestamp_millis() / 1000 * 1000 - 2 * DAY;
    let trial_end = t0 + 7 * DAY;

    // A $1 trial grants 480 machine minutes on Cloud machines, no pay as you go.
    project(
        &control,
        &sub(
            "user-trial",
            "sub-trial",
            plans::CLOUD_OFFER,
            true,
            t0,
            trial_end,
        ),
        t0,
    )
    .await;
    let p = period(&pool, "user-trial", t0 + HOUR).await;
    assert_eq!(p["plan_id"], "cloud-trial");
    assert_eq!(p["included_provider_cost_micros"], 1_000_000);
    assert_eq!(p["overage_cap_micros"], 0);
    assert_eq!(trial_state(&pool, "sub-trial").await, "active");
    let summary = store
        .billing_summary("user-trial", t0 + HOUR)
        .await
        .unwrap();
    let plan = summary.plan.clone().unwrap();
    assert!(plan.trial);
    assert_eq!(plan.trial_ends_at, Some(trial_end));
    assert_eq!(plan.included_machine_minutes, 480);
    assert!(!plan.pay_as_you_go);
    assert!(capacity(&pool, "user-trial", t0 + HOUR).await.is_ok());
    assert!(size_allowed(Some(plan.plan_id), "large").is_ok());

    // Once per card: another account with the same card gets no allowance.
    let mut copycat = sub(
        "user-copycat",
        "sub-copycat",
        plans::CLOUD_OFFER,
        true,
        t0,
        trial_end,
    );
    copycat.card_fingerprint = Some("fp-user-trial".into());
    project(&control, &copycat, t0).await;
    assert_eq!(trial_state(&pool, "sub-copycat").await, "rejected");
    assert_eq!(
        capacity(&pool, "user-copycat", t0 + HOUR)
            .await
            .unwrap_err(),
        "cloud_usage_hold"
    );
    let held = store
        .billing_summary("user-copycat", t0 + HOUR)
        .await
        .unwrap();
    assert_eq!(
        held.plan.unwrap().hold_reason,
        Some(HoldReason::TrialUnavailable)
    );
    // Once per account: a second trial subscription is rejected too.
    let mut again = sub(
        "user-trial",
        "sub-trial-2",
        plans::CLOUD_OFFER,
        true,
        t0 + DAY,
        trial_end + DAY,
    );
    again.card_fingerprint = Some("fp-other-card".into());
    let mut tx = pool.begin().await.unwrap();
    control
        .project_subscription(&mut tx, "stripe", "evt-again", &again, t0, true)
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    let rejected: bool = sqlx::query_scalar("SELECT NOT EXISTS(SELECT 1 FROM api_cloud_trials WHERE subscription_id='sub-trial-2' AND state<>'rejected')").fetch_one(&pool).await.unwrap();
    assert!(rejected);

    // Asleep time is free; provider cost is still recorded for margin.
    settle(
        &pool,
        "user-trial",
        "asleep",
        t0 + 2 * HOUR,
        Some(0),
        400_000,
        16 * GIB,
    )
    .await;
    let used: i64 = sqlx::query_scalar("SELECT COALESCE(SUM(amount_micros),0)::bigint FROM api_cloud_billing_ledger WHERE period_id=$1 AND kind='machine-time'").bind(p["period_id"].as_str()).fetch_one(&pool).await.unwrap();
    assert_eq!(used, 0);
    let cost: i64 = sqlx::query_scalar("SELECT COALESCE(SUM(amount_micros),0)::bigint FROM api_cloud_billing_ledger WHERE period_id=$1 AND kind='provider-cost'").bind(p["period_id"].as_str()).fetch_one(&pool).await.unwrap();
    assert_eq!(cost, 400_000);
    // 2 awake hours on 4 vCPU / 16 GB use the whole trial: computers pause.
    settle(
        &pool,
        "user-trial",
        "awake-2h",
        t0 + 3 * HOUR,
        Some(2 * HOUR),
        9_000_000,
        16 * GIB,
    )
    .await;
    let p = period(&pool, "user-trial", t0 + 4 * HOUR).await;
    assert_eq!(p["usage_hold"], true);
    assert_eq!(p["hold_reason"], "trial-allowance-used");
    assert_eq!(
        capacity(&pool, "user-trial", t0 + 4 * HOUR)
            .await
            .unwrap_err(),
        "cloud_usage_hold"
    );
    let trial = store
        .billing_summary("user-trial", t0 + 4 * HOUR)
        .await
        .unwrap()
        .plan
        .unwrap();
    assert_eq!(trial.used_machine_minutes, 480);
    assert_eq!(trial.remaining_machine_minutes, 0);
    assert_eq!(
        trial.extra_charge_micros, 0,
        "no pay as you go during the trial"
    );
    let charged: i64 = sqlx::query_scalar("SELECT COALESCE(SUM(amount_micros),0)::bigint FROM api_cloud_billing_ledger WHERE kind='overage-charge'").fetch_one(&pool).await.unwrap();
    assert_eq!(charged, 0);

    // Day 7: the subscription renews as Cloud with 9,600 machine minutes.
    let mut renewed = sub(
        "user-trial",
        "sub-trial",
        plans::CLOUD_OFFER,
        false,
        trial_end,
        trial_end + 30 * DAY,
    );
    renewed.status = "active".into();
    project(&control, &renewed, trial_end).await;
    assert_eq!(trial_state(&pool, "sub-trial").await, "converted");
    let cloud = period(&pool, "user-trial", trial_end + HOUR).await;
    assert_eq!(cloud["plan_id"], "cloud");
    assert_eq!(cloud["included_provider_cost_micros"], 20_000_000);
    assert_eq!(cloud["overage_cap_micros"], 25_000_000);
    assert_eq!(cloud["usage_hold"], false);
    assert!(
        capacity(&pool, "user-trial", trial_end + HOUR)
            .await
            .is_ok()
    );

    // "Start Cloud now" ends the trial early: the trial period ends where the
    // paid period starts, so periods never overlap.
    project(
        &control,
        &sub(
            "user-early",
            "sub-early",
            plans::CLOUD_OFFER,
            true,
            t0,
            trial_end,
        ),
        t0,
    )
    .await;
    let now = t0 + DAY;
    project(
        &control,
        &sub(
            "user-early",
            "sub-early",
            plans::CLOUD_OFFER,
            false,
            now,
            now + 30 * DAY,
        ),
        now,
    )
    .await;
    let trial_period: i64 = sqlx::query_scalar("SELECT period_end FROM api_cloud_billing_periods WHERE account_id='user-early' AND period_start=$1").bind(t0).fetch_one(&pool).await.unwrap();
    assert_eq!(trial_period, now);
    assert_eq!(
        period(&pool, "user-early", now + HOUR).await["plan_id"],
        "cloud"
    );
    assert_eq!(trial_state(&pool, "sub-early").await, "converted");

    // Cancelled during the trial: no paid period, the trial just ends.
    project(
        &control,
        &sub(
            "user-cancel",
            "sub-cancel",
            plans::CLOUD_OFFER,
            true,
            t0,
            trial_end,
        ),
        t0,
    )
    .await;
    let mut cancelled = sub(
        "user-cancel",
        "sub-cancel",
        plans::CLOUD_OFFER,
        false,
        t0,
        t0 + DAY,
    );
    cancelled.status = "ended".into();
    project(&control, &cancelled, t0 + 2 * DAY).await;
    assert_eq!(trial_state(&pool, "sub-cancel").await, "ended");
    let p = period(&pool, "user-cancel", t0 + HOUR).await;
    assert_eq!(p["plan_id"], "cloud-trial");
    assert_eq!(p["status"], "ended");
    let paid: i64 = sqlx::query_scalar("SELECT count(*) FROM api_cloud_billing_periods WHERE account_id='user-cancel' AND plan_id='cloud'").fetch_one(&pool).await.unwrap();
    assert_eq!(paid, 0);

    // Cloud: past the allowance, extra machine minutes bill at the same rate
    // (no markup) up to the cap, then computers pause.
    project(
        &control,
        &sub(
            "user-cloud",
            "sub-cloud",
            plans::CLOUD_OFFER,
            false,
            t0,
            t0 + 30 * DAY,
        ),
        t0,
    )
    .await;
    settle(
        &pool,
        "user-cloud",
        "cloud-52h",
        t0 + HOUR,
        Some(52 * HOUR),
        30_000_000,
        16 * GIB,
    )
    .await;
    let s = store
        .billing_summary("user-cloud", t0 + 2 * HOUR)
        .await
        .unwrap();
    let plan = s.plan.clone().unwrap();
    assert_eq!(plan.included_machine_minutes, 9_600);
    assert_eq!(plan.used_machine_minutes, 12_480);
    assert_eq!(plan.extra_machine_minutes, 2_880);
    assert_eq!(plan.extra_charge_micros, 6_000_000);
    assert_eq!(s.markup_basis_points, 0);
    assert_eq!(
        s.provider_cost_micros, 26_000_000,
        "list value, never provider cost"
    );
    let exported: i64 = sqlx::query_scalar("SELECT COALESCE(SUM(amount_cents),0)::bigint FROM api_cloud_billing_outbox WHERE account_id='user-cloud'").fetch_one(&pool).await.unwrap();
    assert_eq!(
        exported, 600,
        "pay as you go is exported in cents to the meter"
    );
    // Lower the cap to just above what is charged, then use one more hour.
    store
        .billing_set_cap(
            "user-cloud",
            BillingCapRequest {
                overage_cap_micros: 6_250_000,
                idempotency_key: "cap-1".into(),
            },
            t0 + 2 * HOUR,
        )
        .await
        .unwrap();
    settle(
        &pool,
        "user-cloud",
        "cloud-1h",
        t0 + 3 * HOUR,
        Some(HOUR),
        200_000,
        16 * GIB,
    )
    .await;
    let held = store
        .billing_summary("user-cloud", t0 + 4 * HOUR)
        .await
        .unwrap();
    let plan = held.plan.clone().unwrap();
    assert!(plan.usage_hold);
    assert_eq!(plan.hold_reason, Some(HoldReason::CapReached));
    assert_eq!(
        plan.extra_charge_micros, 6_250_000,
        "never charged past the cap"
    );
    assert_eq!(
        capacity(&pool, "user-cloud", t0 + 4 * HOUR)
            .await
            .unwrap_err(),
        "cloud_usage_hold"
    );
    // Raising the cap resumes.
    store
        .billing_set_cap(
            "user-cloud",
            BillingCapRequest {
                overage_cap_micros: 25_000_000,
                idempotency_key: "cap-2".into(),
            },
            t0 + 4 * HOUR,
        )
        .await
        .unwrap();
    assert!(capacity(&pool, "user-cloud", t0 + 4 * HOUR).await.is_ok());
    // Nothing a person sees names the provider.
    let usage = store
        .billing_usage("user-cloud", None, 50, t0 + 4 * HOUR)
        .await
        .unwrap();
    assert!(usage.items.iter().all(|i| i.provider == "cloud"));
    let item = usage
        .items
        .iter()
        .find(|i| i.entry_id == "cloud-52h")
        .unwrap();
    assert_eq!(item.machine_rate, Some(4));
    assert_eq!(item.machine_minutes, Some(12_480));
    // Machine-image builds settle under their own kind; the page still loads
    // and shows them as image builds instead of rejecting every row.
    sqlx::query("UPDATE api_cloud_billing_usage SET resource_kind='machine-image' WHERE entry_id='cloud-52h'")
        .execute(&pool)
        .await
        .unwrap();
    let with_image = store
        .billing_usage("user-cloud", None, 50, t0 + 4 * HOUR)
        .await
        .unwrap();
    let image = with_image
        .items
        .iter()
        .find(|i| i.entry_id == "cloud-52h")
        .unwrap();
    assert_eq!(image.resource_kind, "build");
    sqlx::query(
        "UPDATE api_cloud_billing_usage SET resource_kind='workspace' WHERE entry_id='cloud-52h'",
    )
    .execute(&pool)
    .await
    .unwrap();
    for text in [
        serde_json::to_string(&held).unwrap(),
        serde_json::to_string(&usage).unwrap(),
    ] {
        assert!(!names_infrastructure(&text), "{text}");
    }

    // Cloud Max: larger machines use machine minutes twice as fast.
    project(
        &control,
        &sub(
            "user-max",
            "sub-max",
            plans::CLOUD_MAX_OFFER,
            false,
            t0,
            t0 + 30 * DAY,
        ),
        t0,
    )
    .await;
    settle(
        &pool,
        "user-max",
        "max-1h",
        t0 + HOUR,
        Some(HOUR),
        300_000,
        32 * GIB,
    )
    .await;
    let max = store
        .billing_summary("user-max", t0 + 2 * HOUR)
        .await
        .unwrap()
        .plan
        .unwrap();
    assert_eq!(max.included_machine_minutes, 24_000);
    assert_eq!(max.used_machine_minutes, 480);
    assert!(size_allowed(Some(max.plan_id), "large").is_ok());
    assert_eq!(
        current_plan(&pool, "user-max", t0 + HOUR).await.unwrap(),
        Some(PlanId::CloudMax)
    );
    // Upgrading in place changes the allowance, not the usage already accrued.
    for (offer, id, allowance, hour) in [
        (plans::CLOUD_MAX_2X_OFFER, PlanId::CloudMax2x, 48_000, 2),
        (plans::CLOUD_MAX_4X_OFFER, PlanId::CloudMax4x, 96_000, 3),
    ] {
        project(
            &control,
            &sub("user-max", "sub-max", offer, false, t0, t0 + 30 * DAY),
            t0 + hour * HOUR,
        )
        .await;
        let upgraded = store
            .billing_summary("user-max", t0 + hour * HOUR)
            .await
            .unwrap()
            .plan
            .unwrap();
        assert_eq!(upgraded.plan_id, id);
        assert_eq!(upgraded.included_machine_minutes, allowance);
        assert_eq!(upgraded.used_machine_minutes, 480);
    }

    pool.close().await;
    sqlx::raw_sql(&format!("DROP SCHEMA {} CASCADE", db.schema))
        .execute(&db.admin)
        .await
        .unwrap();
}

async fn workspace(pool: &PgPool, owner: &str, id: &str, created: i64, config: Value) {
    sqlx::query("INSERT INTO api_cloud_workspaces(workspace_id,account_id,project_id,build_id,provider,chat_id,initial_session_id,branch,base_ref,state,desired_state,status_code,idempotency_key,request_config,next_action_at,created_at,updated_at,last_activity_at) VALUES($1,$2,'p','b','boxd',$1,$1,$1,'main','ready','ready','ready',$1,$3,$4,$4,$4,$4)")
        .bind(id).bind(owner).bind(config).bind(created).execute(pool).await.unwrap();
}
async fn lifecycle(pool: &PgPool, workspace: &str, action: &str, phase: &str, at: i64) {
    sqlx::query("INSERT INTO zuse_rust_lifecycle_operations(operation_id,workspace_id,command_id,generation,source_machine_id,storage_incarnation_id,action,phase,provider_effects,created_at,updated_at) VALUES($1,$2,$1,1,'m','i',$3,$4,jsonb_build_object('timings',jsonb_build_object($4::text,$5::bigint)),$5,$5)")
        .bind(uuid::Uuid::new_v4().to_string()).bind(workspace).bind(action).bind(phase).bind(at).execute(pool).await.unwrap();
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn unsettled_machine_time_is_estimated_after_settled_time() {
    let db = database().await;
    let pool = db.pool.clone();
    let owner = "user-cloud";
    sqlx::query("INSERT INTO zuse_rust_control_owners VALUES('billing',$1,'rust',1,0)")
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();
    // Computers here need no project or build.
    sqlx::raw_sql("ALTER TABLE api_cloud_workspaces DROP CONSTRAINT api_cloud_workspaces_project_id_api_cloud_projects_project_id_fk, DROP CONSTRAINT api_cloud_workspaces_build_id_api_cloud_project_builds_build_id_fk")
        .execute(&pool)
        .await
        .unwrap();
    let control = BillingControl::from_pool(pool.clone(), vec![owner.to_owned()]);
    let store = Store::from_pool(pool.clone()).with_billing_control(control.clone());
    let t0 = chrono::Utc::now().timestamp_millis() / DAY * DAY - 10 * DAY;
    let today = t0 + 3 * DAY;
    let now = today + 6 * HOUR;
    project(
        &control,
        &sub(
            owner,
            "sub-cloud",
            plans::CLOUD_OFFER,
            false,
            t0,
            t0 + 30 * DAY,
        ),
        t0,
    )
    .await;
    // An older computer, settled through midnight: two awake hours yesterday.
    let old = format!("ws-{owner}");
    workspace(&pool, owner, &old, t0 + DAY, json!({})).await;
    settle(
        &pool,
        owner,
        "entry-old",
        today,
        Some(2 * HOUR),
        1,
        16 * GIB,
    )
    .await;
    // Awake across midnight, paused 02:00–05:00 today, awake since.
    lifecycle(&pool, &old, "pause", "paused", today + 2 * HOUR).await;
    lifecycle(&pool, &old, "resume", "ready", today + 5 * HOUR).await;
    // A large computer created today at 04:00, awake since.
    workspace(
        &pool,
        owner,
        "ws-new",
        today + 4 * HOUR,
        json!({"computerSizeId":"large"}),
    )
    .await;
    // A computer on the person's own provider connection is not billed.
    workspace(
        &pool,
        owner,
        "ws-own",
        t0,
        json!({"providerConnectionId":"conn"}),
    )
    .await;

    let p = period(&pool, owner, now).await;
    let mut conn = pool.acquire().await.unwrap();
    let one = crate::billing::unsettled::unsettled(&mut conn, &p, Some(&old), now)
        .await
        .unwrap()
        .unwrap();
    // 00:00–02:00 and 05:00–06:00 at 4 machine minutes a minute; the time
    // before midnight is already settled and not counted again.
    assert_eq!(one.minutes(), 3 * 60 * 4);
    assert_eq!(one.settled_through, Some(today));
    let new = crate::billing::unsettled::unsettled(&mut conn, &p, Some("ws-new"), now)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(new.minutes(), 2 * 60 * 8);
    assert_eq!(new.settled_through, None);
    drop(conn);

    let plan = store
        .billing_summary(owner, now)
        .await
        .unwrap()
        .plan
        .unwrap();
    assert_eq!(plan.used_machine_minutes, 2 * 60 * 4);
    assert_eq!(plan.estimated_machine_minutes, 3 * 60 * 4 + 2 * 60 * 8);
    assert_eq!(plan.settled_through, Some(today));
    let shown = plan.with_estimate();
    assert_eq!(
        shown.used_machine_minutes,
        2 * 60 * 4 + 3 * 60 * 4 + 2 * 60 * 8
    );
    assert_eq!(
        shown.remaining_machine_minutes,
        9_600 - shown.used_machine_minutes
    );

    // Once today settles, its time moves from the estimate to settled.
    settle(
        &pool,
        owner,
        "entry-today",
        today + DAY,
        Some(3 * HOUR),
        1,
        16 * GIB,
    )
    .await;
    let plan = store
        .billing_summary(owner, today + DAY + HOUR)
        .await
        .unwrap()
        .plan
        .unwrap();
    assert_eq!(plan.used_machine_minutes, 5 * 60 * 4);
    assert_eq!(plan.settled_through, Some(today + DAY));
    // The old computer's first hour after midnight, and the new one (nothing
    // settled for it) since it was created.
    assert_eq!(plan.estimated_machine_minutes, 60 * 4 + 21 * 60 * 8);

    // Deleted computers: one that slept from its first hour adds that hour, one
    // that ran until it was deleted adds all its time, until the day it was
    // deleted has had a day to settle.
    let estimate = async |id: &str, now: i64| {
        let p = period(&pool, owner, now).await;
        let mut conn = pool.acquire().await.unwrap();
        crate::billing::unsettled::unsettled(&mut conn, &p, Some(id), now)
            .await
            .unwrap()
            .unwrap()
            .minutes()
    };
    for (id, config) in [
        ("ws-slept", json!({"asleepSince": today + HOUR})),
        ("ws-ran", json!({})),
    ] {
        workspace(&pool, owner, id, today, config).await;
        sqlx::query("UPDATE api_cloud_workspaces SET state='deleted',desired_state='deleted',deleted_at=$2 WHERE workspace_id=$1")
            .bind(id).bind(today + 10 * HOUR).execute(&pool).await.unwrap();
    }
    assert_eq!(estimate("ws-slept", today + 12 * HOUR).await, 60 * 4);
    assert_eq!(estimate("ws-ran", today + 12 * HOUR).await, 10 * 60 * 4);
    assert_eq!(estimate("ws-ran", today + DAY + HOUR).await, 10 * 60 * 4);
    assert_eq!(estimate("ws-ran", today + 2 * DAY + HOUR).await, 0);

    pool.close().await;
    sqlx::raw_sql(&format!("DROP SCHEMA {} CASCADE", db.schema))
        .execute(&db.admin)
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn machine_time_our_faults_caused_is_credited_or_never_billed() {
    use crate::billing::corrections::MachineTimeCredit;
    use crate::billing::settlement::{ASLEEP_IN_LIFECYCLE, Excluded, asleep_throughout};
    let db = database().await;
    let pool = db.pool.clone();
    let owner = "user-trial";
    sqlx::query("INSERT INTO zuse_rust_control_owners VALUES('billing',$1,'rust',1,0)")
        .bind(owner)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::raw_sql("ALTER TABLE api_cloud_workspaces DROP CONSTRAINT api_cloud_workspaces_project_id_api_cloud_projects_project_id_fk, DROP CONSTRAINT api_cloud_workspaces_build_id_api_cloud_project_builds_build_id_fk")
        .execute(&pool)
        .await
        .unwrap();
    let control = BillingControl::from_pool(pool.clone(), vec![owner.to_owned()]);
    let store = Store::from_pool(pool.clone()).with_billing_control(control.clone());
    let t0 = chrono::Utc::now().timestamp_millis() / 1000 * 1000 - 2 * DAY;
    project(
        &control,
        &sub(
            owner,
            "sub-trial",
            plans::CLOUD_OFFER,
            true,
            t0,
            t0 + 7 * DAY,
        ),
        t0,
    )
    .await;
    let p = period(&pool, owner, t0 + HOUR).await;
    let period_id = p["period_id"].as_str().unwrap().to_owned();
    let sum = |kind: &'static str| {
        let pool = pool.clone();
        let period_id = period_id.clone();
        async move {
            let total: i64 = sqlx::query_scalar("SELECT COALESCE(SUM(amount_micros),0)::bigint FROM api_cloud_billing_ledger WHERE period_id=$1 AND kind=$2")
                .bind(period_id).bind(kind).fetch_one(&pool).await.unwrap();
            total
        }
    };

    // A computer billed for 4 hours, including 3 past its archive: the whole trial
    // and more is used, and computers are held.
    settle(
        &pool,
        owner,
        "fault-4h",
        t0 + 3 * HOUR,
        Some(4 * HOUR),
        9_000_000,
        16 * GIB,
    )
    .await;
    assert_eq!(
        period(&pool, owner, t0 + 4 * HOUR).await["usage_hold"],
        true
    );
    assert_eq!(sum("included-allowance").await, 1_000_000);
    assert_eq!(sum("overage-provider-cost").await, 1_000_000);
    let credit = [MachineTimeCredit {
        entry_id: "fault-4h".into(),
        awake_ms: 3 * HOUR,
    }];

    // A dry run reports and writes nothing.
    let plan = control
        .credit_machine_time(
            owner,
            "test-credit",
            "awake-while-archived",
            &credit,
            false,
            t0 + 4 * HOUR,
        )
        .await
        .unwrap();
    assert!(!plan.applied);
    assert_eq!(plan.credit_micros, 1_500_000);
    assert_eq!(plan.credit_machine_minutes, 720);
    assert_eq!(sum("machine-time").await, 2_000_000);

    // Applied: one real hour remains, overage is reversed first, the hold lifts.
    control
        .credit_machine_time(
            owner,
            "test-credit",
            "awake-while-archived",
            &credit,
            true,
            t0 + 4 * HOUR,
        )
        .await
        .unwrap();
    assert_eq!(sum("machine-time").await, 500_000);
    assert_eq!(sum("overage-provider-cost").await, 0);
    assert_eq!(sum("included-allowance").await, 500_000);
    assert_eq!(
        sum("provider-cost").await,
        9_000_000,
        "provider cost stays as reported"
    );
    let after = period(&pool, owner, t0 + 4 * HOUR).await;
    assert_eq!(after["usage_hold"], false);
    let usage = store
        .billing_summary(owner, t0 + 4 * HOUR)
        .await
        .unwrap()
        .plan
        .unwrap();
    assert_eq!(usage.used_machine_minutes, 240);
    let page = store
        .billing_usage(owner, None, 10, t0 + 4 * HOUR)
        .await
        .unwrap();
    let item = page
        .items
        .iter()
        .find(|i| i.entry_id == "fault-4h")
        .unwrap();
    assert_eq!(item.status, "corrected");
    assert_eq!(
        item.awake_ms,
        Some(HOUR),
        "Usage shows only real awake time"
    );
    assert_eq!(item.machine_minutes, Some(240));
    // Once only.
    assert_eq!(
        control
            .credit_machine_time(
                owner,
                "test-credit-2",
                "awake-while-archived",
                &credit,
                true,
                t0 + 4 * HOUR
            )
            .await
            .unwrap_err()
            .code,
        "billing_credit_entry_already_corrected"
    );

    // Settlement never bills a segment our lifecycle had the computer asleep.
    let ws = format!("ws-{owner}");
    workspace(&pool, owner, &ws, t0, json!({})).await;
    lifecycle(&pool, &ws, "archive", "paused", t0 + HOUR).await;
    let resource = json!({"accountId":owner,"kind":"workspace","id":ws,"createdAt":t0,"config":{}});
    let mut tx = pool.begin().await.unwrap();
    assert!(
        asleep_throughout(&mut tx, &resource, t0 + 2 * HOUR, t0 + 6 * HOUR)
            .await
            .unwrap()
    );
    assert!(
        !asleep_throughout(&mut tx, &resource, t0, t0 + 6 * HOUR)
            .await
            .unwrap(),
        "awake before its archive"
    );
    tx.rollback().await.unwrap();
    let mut tx = pool.begin().await.unwrap();
    settle_segment(
        &mut tx,
        &resource,
        UsageIdentity {
            provider: "boxd",
            entry: "backup-wake",
            event: "backup-wake",
            execution: "backup-wake",
            machine: None,
            awake_ms: Some(4 * HOUR),
            excluded: Some(Excluded {
                awake_ms: 4 * HOUR,
                reason: ASLEEP_IN_LIFECYCLE,
            }),
        },
        &p,
        t0 + 2 * HOUR,
        t0 + 6 * HOUR,
        300_000,
        4,
        16 * GIB,
        t0 + 7 * HOUR,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(sum("machine-time").await, 500_000, "no machine time billed");
    let (status, metadata): (String, Value) = sqlx::query_as("SELECT u.status,l.metadata FROM api_cloud_billing_usage u JOIN api_cloud_billing_ledger l ON l.entry_id='ledger:machine-time:'||u.entry_id WHERE u.entry_id='backup-wake'")
        .fetch_one(&pool).await.unwrap();
    assert_eq!(status, "corrected");
    assert_eq!(metadata["awakeMs"], 0);
    assert_eq!(metadata["correction"]["reason"], ASLEEP_IN_LIFECYCLE);
    assert_eq!(metadata["correction"]["originalAwakeMs"], 4 * HOUR);

    // Also once the chat is deleted and its lifecycle record is gone.
    let deleted = json!({"accountId":owner,"kind":"workspace","id":"ws-gone","createdAt":t0,"config":{"asleepSince":t0 + HOUR}});
    let mut tx = pool.begin().await.unwrap();
    for (from, asleep) in [(t0 + 2 * HOUR, true), (t0 + HOUR / 2, false)] {
        assert_eq!(
            asleep_throughout(&mut tx, &deleted, from, t0 + 6 * HOUR)
                .await
                .unwrap(),
            asleep
        );
    }
    tx.rollback().await.unwrap();

    // A resume inside the segment is the account's own use.
    lifecycle(&pool, &ws, "resume", "ready", t0 + 8 * HOUR).await;
    let mut tx = pool.begin().await.unwrap();
    assert!(
        !asleep_throughout(&mut tx, &resource, t0 + 7 * HOUR, t0 + 9 * HOUR)
            .await
            .unwrap()
    );
    assert!(
        asleep_throughout(&mut tx, &resource, t0 + 2 * HOUR, t0 + 8 * HOUR)
            .await
            .unwrap()
    );
    tx.rollback().await.unwrap();

    pool.close().await;
    sqlx::raw_sql(&format!("DROP SCHEMA {} CASCADE", db.schema))
        .execute(&db.admin)
        .await
        .unwrap();
}
