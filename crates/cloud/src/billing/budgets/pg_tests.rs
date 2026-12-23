use super::*;
use serde_json::json;
use sqlx::PgPool;

const OWNER: &str = "organization:team";
const DOLLAR: i64 = 1_000_000;

async fn database() -> PgPool {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL")
        .expect("isolated localhost PostgreSQL required");
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("127.0.0.1" | "localhost" | "::1")
    ));
    let admin = PgPool::connect(&url).await.unwrap();
    let schema = format!("budgets_{}", uuid::Uuid::new_v4().simple());
    sqlx::raw_sql(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let mut scoped = reqwest::Url::parse(&url).unwrap();
    scoped
        .query_pairs_mut()
        .append_pair("options", &format!("-csearch_path={schema}"));
    let pool = PgPool::connect(scoped.as_str()).await.unwrap();
    for sql in [
        include_str!("../../../migrations/0000_application.sql"),
        include_str!("../../../migrations/0001_control_plane.sql"),
        include_str!("../../../migrations/0061_agent_usage.sql"),
        include_str!("../../../migrations/0107_model_usage.sql"),
    ] {
        sqlx::raw_sql(sql).execute(&pool).await.unwrap();
    }
    // Only the computers' creators matter here, not their projects.
    sqlx::raw_sql("DO $$ DECLARE c record; BEGIN FOR c IN SELECT conname FROM pg_constraint WHERE conrelid='api_cloud_workspaces'::regclass AND contype='f' LOOP EXECUTE format('ALTER TABLE api_cloud_workspaces DROP CONSTRAINT %I', c.conname); END LOOP; END $$")
        .execute(&pool)
        .await
        .unwrap();
    for member in ["om_ada", "om_bo"] {
        sqlx::query("INSERT INTO api_cloud_workspaces(workspace_id,account_id,project_id,build_id,provider,chat_id,initial_session_id,branch,base_ref,state,desired_state,status_code,idempotency_key,request_config,next_action_at,created_at,updated_at,last_activity_at) VALUES($1,$2,'p','b','boxd',$1,$1,$1,'main','ready','ready','ready',$1,$3,0,0,0,0)")
            .bind(format!("ws-{member}"))
            .bind(OWNER)
            .bind(json!({"sharingPolicy":{"creatorSubject":member,"creatorMembershipId":member}}))
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO zuse_cloud_agent_usage_sessions VALUES($1,'chat',false,NULL,0)")
            .bind(format!("ws-{member}"))
            .execute(&pool)
            .await
            .unwrap();
    }
    pool
}
async fn install(pool: &PgPool) {
    sqlx::raw_sql(include_str!(
        "../../../migrations/0120_workspace_budgets.sql"
    ))
    .execute(pool)
    .await
    .unwrap();
}
/// An agent on `member`'s computer used `micros` worth of tokens at `at`.
async fn agent_use(pool: &PgPool, member: &str, id: &str, micros: i64, at: i64) {
    sqlx::query("INSERT INTO zuse_cloud_agent_usage_records VALUES($1,'chat',$2,$3,$3,$4)")
        .bind(format!("ws-{member}"))
        .bind(id)
        .bind(at)
        .bind(json!({"costUsd": micros as f64 / 1e6}))
        .execute(pool)
        .await
        .unwrap();
}
async fn start(pool: &PgPool, member: &str, at: i64) -> Result<(), &'static str> {
    let mut tx = pool.begin().await.unwrap();
    let result = crate::billing::budgets::require(&mut tx, OWNER, Some(member), at).await;
    tx.rollback().await.unwrap();
    result.map_err(|error| match error.code {
        WORKSPACE_REACHED => WORKSPACE_REACHED,
        MEMBER_REACHED => MEMBER_REACHED,
        other => panic!("{other}"),
    })
}
fn update(revision: i64, workspace: Option<i64>, bo: Option<i64>) -> BudgetsUpdate {
    BudgetsUpdate {
        expected_revision: revision,
        workspace: workspace.map(|dollars| Budget {
            limit_micros: dollars * DOLLAR,
            at_limit: AtLimit::Pause,
        }),
        members: bo
            .map(|dollars| MemberBudget {
                membership_id: "om_bo".into(),
                limit_micros: dollars * DOLLAR,
                at_limit: AtLimit::Pause,
            })
            .into_iter()
            .collect(),
    }
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn budgets_pause_new_turns_by_level_and_resume_when_raised() {
    let pool = database().await;
    let store = Store::from_pool(pool.clone());
    let now = chrono::Utc::now();
    let ms = now.timestamp_millis();
    // Before the migration, and before anyone sets a budget, nothing limits.
    start(&pool, "om_bo", ms).await.unwrap();
    install(&pool).await;
    agent_use(&pool, "om_bo", "a", 9 * DOLLAR, ms).await;
    start(&pool, "om_bo", ms).await.unwrap();
    let unset = store.budgets(OWNER, Some("om_bo"), true).await.unwrap();
    assert!(!unset.any() && unset.members.is_empty() && unset.workspace.spent_micros == 0);

    // Bo has $10 of the workspace's $30.
    store
        .set_budgets(OWNER, "user-owner", &update(0, Some(30), Some(10)))
        .await
        .unwrap();
    start(&pool, "om_bo", ms).await.unwrap();
    let seen = store.budgets(OWNER, Some("om_bo"), false).await.unwrap();
    assert!(!seen.notice.as_ref().unwrap().reached, "90% is a warning");

    // His own computer adds two dollars; the report repeats and never falls.
    let mut report = LocalSpend {
        device_id: "laptop".into(),
        month: month(now).0,
        spent_micros: 2 * DOLLAR,
    };
    for micros in [2 * DOLLAR, 2 * DOLLAR, 0] {
        report.spent_micros = micros;
        store
            .report_local_spend(OWNER, "om_bo", &report)
            .await
            .unwrap();
    }
    let seen = store.budgets(OWNER, Some("om_bo"), false).await.unwrap();
    assert_eq!(seen.mine().unwrap().spent_micros, 11 * DOLLAR);
    // Many turns at once are all refused, and only Bo's.
    for turn in futures::future::join_all((0..8).map(|_| start(&pool, "om_bo", ms))).await {
        assert_eq!(turn, Err(MEMBER_REACHED));
    }
    start(&pool, "om_ada", ms).await.unwrap();

    // Ada uses what the workspace has left: everyone waits.
    agent_use(&pool, "om_ada", "a", 19 * DOLLAR, ms).await;
    assert_eq!(start(&pool, "om_ada", ms).await, Err(WORKSPACE_REACHED));
    assert_eq!(start(&pool, "om_bo", ms).await, Err(WORKSPACE_REACHED));

    // Members see their own row, those who manage budgets see everyone's.
    let own = store.budgets(OWNER, Some("om_ada"), false).await.unwrap();
    assert_eq!(own.members.len(), 1);
    assert_eq!(own.members[0].id.as_deref(), Some("om_ada"));
    let all = store.budgets(OWNER, Some("om_ada"), true).await.unwrap();
    assert_eq!(all.members.len(), 2);

    // A stale form changes nothing; raising both lets work go on at once.
    let stale = store
        .set_budgets(OWNER, "user-owner", &update(0, Some(90), None))
        .await
        .unwrap_err();
    assert_eq!(stale.code, "budgets_changed");
    store
        .set_budgets(OWNER, "user-owner", &update(1, Some(60), Some(20)))
        .await
        .unwrap();
    start(&pool, "om_ada", ms).await.unwrap();
    start(&pool, "om_bo", ms).await.unwrap();

    // Next month starts from zero for everyone.
    store
        .set_budgets(OWNER, "user-owner", &update(2, Some(1), None))
        .await
        .unwrap();
    assert_eq!(start(&pool, "om_bo", ms).await, Err(WORKSPACE_REACHED));
    start(&pool, "om_bo", month(now).2).await.unwrap();
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn one_request_seen_by_the_ledger_and_the_agent_counts_once() {
    let pool = database().await;
    install(&pool).await;
    let now = chrono::Utc::now();
    let ms = now.timestamp_millis();
    sqlx::query("INSERT INTO api_cloud_billing_periods(period_id,account_id,provider_subscription_id,billing_provider,status,currency,period_start,period_end,base_price_micros,included_provider_cost_micros,markup_basis_points,price_catalog_version,overage_cap_micros,created_at,updated_at) VALUES('p',$1,'s','stripe','active','USD',$2,$3,0,0,0,'v',0,0,0)")
        .bind(OWNER)
        .bind(ms - 1000)
        .bind(ms + 1000)
        .execute(&pool)
        .await
        .unwrap();
    for (entry, amount, metadata) in [
        (
            "shared",
            6 * DOLLAR,
            json!({"memberMicros":{"om_ada":2 * DOLLAR,"om_bo":4 * DOLLAR}}),
        ),
        // Half of this one was credited back after it was shared out.
        (
            "credited",
            DOLLAR,
            json!({"memberMicros":{"om_ada":2 * DOLLAR}}),
        ),
        ("nobody", DOLLAR, json!({})),
    ] {
        sqlx::query("INSERT INTO api_cloud_billing_ledger(entry_id,period_id,account_id,kind,amount_micros,source_id,metadata,occurred_at,created_at) VALUES($1,'p',$2,'machine-time',$3,$1,$4,$5,$5)")
            .bind(entry)
            .bind(OWNER)
            .bind(amount)
            .bind(metadata)
            .bind(ms)
            .execute(&pool)
            .await
            .unwrap();
    }
    // $3 billed by Zuse on Ada's computer, where agents used $5 in all.
    sqlx::query("INSERT INTO api_cloud_model_usage(account_id,request_id,period_id,chat_id,model,membership_id,estimate_micros,held_micros,rate_basis_points,actual_micros,charge_micros,state,created_at,expires_at,finished_at) VALUES($1,'r','p','ws-om_ada','m','om_ada',1,1,1,1,$2,'settled',$3,$3,$3)")
        .bind(OWNER)
        .bind(3 * DOLLAR)
        .bind(ms)
        .execute(&pool)
        .await
        .unwrap();
    agent_use(&pool, "om_ada", "a", 5 * DOLLAR, ms).await;
    let mut db = pool.acquire().await.unwrap();
    let spend = spend(&mut db, OWNER, now).await.unwrap();
    assert_eq!(spend.members["om_ada"], (2 + 1 + 5) * DOLLAR);
    assert_eq!(spend.members["om_bo"], 4 * DOLLAR);
    assert_eq!(spend.total, (8 + 4 + 1) * DOLLAR);
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn agent_use_on_a_shared_computer_is_charged_to_who_sent_the_turn() {
    let pool = database().await;
    install(&pool).await;
    sqlx::raw_sql("CREATE TABLE zuse_rust_task_command_execution(workspace_id text, command_id text, usage_membership_id text, usage_started_at bigint)")
        .execute(&pool)
        .await
        .unwrap();
    let store = Store::from_pool(pool.clone());
    let now = chrono::Utc::now();
    // Inside the month whatever the time of day.
    let ms = month(now).1 + 1_000;
    for (turn, member, at) in [("t1", "om_bo", ms), ("t2", "om_ada", ms + 100)] {
        sqlx::query("INSERT INTO zuse_rust_task_command_execution VALUES('ws-om_ada',$1,$2,$3)")
            .bind(turn)
            .bind(member)
            .bind(at)
            .execute(&pool)
            .await
            .unwrap();
    }
    // Before any turn, in Bo's turn on Ada's computer, then in Ada's own.
    for (id, dollars, at) in [("a", 1, ms - 1), ("b", 6, ms + 50), ("c", 2, ms + 150)] {
        agent_use(&pool, "om_ada", id, dollars * DOLLAR, at).await;
    }
    let mut db = pool.acquire().await.unwrap();
    let seen = spend(&mut db, OWNER, now).await.unwrap();
    assert_eq!(seen.members["om_bo"], 6 * DOLLAR);
    assert_eq!(seen.members["om_ada"], 3 * DOLLAR);
    assert_eq!(seen.total, 9 * DOLLAR);

    // So Bo's own budget is the one that ends, not Ada's.
    store
        .set_budgets(OWNER, "user-owner", &update(0, None, Some(5)))
        .await
        .unwrap();
    let at = now.timestamp_millis();
    assert_eq!(start(&pool, "om_bo", at).await, Err(MEMBER_REACHED));
    start(&pool, "om_ada", at).await.unwrap();
}
