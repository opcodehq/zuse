use super::*;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};

fn config() -> Value {
    json!({
        "runtimeGeneration":2,"gatewayEpoch":2,"runtimeRpcProtocol":"zuse-rpc-v1",
        "commandDeliveryMode":zuse_protocol::cloud_task_commands::MODE,
        "rustCommandAdmissionVersion":2,"rustCommandMailboxEnabled":true,
        "runtimeCredentialExpiresAtMs":9_000_000_000_000_i64,
        "runtimeBootstrapReceipt":{"workspaceId":"ws-bob","generation":2,"gatewayEpoch":2},
        "runtimeCredentialKeyThumbprint":"credential-key","runtimeSigningKeyThumbprint":"signing-key",
        "rustRuntimeStorage":{"storageIncarnationId":"retained-disk"},
        "rustStorageEnrollment":{"phase":"committed","generation":2,"sourceSandboxId":"machine-bob",
            "storageIncarnationId":"retained-disk","credentialKeyThumbprint":"credential-key","signingKeyThumbprint":"signing-key",
            "capabilities":[CAPABILITY,"rust-session-commands-v1",zuse_protocol::cloud_task_commands::CAPABILITY]}
    })
}
fn control(pool: PgPool) -> RuntimeControl {
    let signing = ed25519_dalek::SigningKey::from_bytes(&[71; 32]);
    let jwk = json!({"kty":"OKP","crv":"Ed25519","d":URL_SAFE_NO_PAD.encode([71;32]),"x":URL_SAFE_NO_PAD.encode(signing.verifying_key().as_bytes())});
    let control = RuntimeControl::from_pool(
        pool,
        MasterKey::parse(&URL_SAFE_NO_PAD.encode([72; 32])).unwrap(),
        TicketSigner::from_jwk(&jwk.to_string(), "https://api.example.test").unwrap(),
    )
    .with_creation_accounts(vec!["user-bob".into()]);
    // The scheduler tests use real lifecycle/job DDL and the execution columns
    // they read; schema/provisioning readiness has independent integration tests.
    control.task_command_schema_ready.set(true).unwrap();
    control
}
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn idle_deadline_respects_recent_work_busy_states_scope_and_durable_pause() {
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap();
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("127.0.0.1" | "localhost" | "::1")
    ));
    let admin = PgPool::connect(&url).await.unwrap();
    let schema = format!("idle_{}", uuid::Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let scope = schema.clone();
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(5)
        .after_connect(move |connection, _| {
            let scope = scope.clone();
            Box::pin(async move {
                sqlx::query(&format!("SET search_path={scope}"))
                    .execute(connection)
                    .await?;
                Ok(())
            })
        })
        .connect(&url)
        .await
        .unwrap();
    for ddl in [
        include_str!("../../../../tests/fixtures/legacy-catalog.sql"),
        jobs::MIGRATION,
        MIGRATION,
        include_str!("../../../../migrations/0012_provider_receipts.sql"),
        crate::runtime::mailbox::MIGRATION,
    ] {
        sqlx::raw_sql(ddl).execute(&pool).await.unwrap();
    }
    sqlx::raw_sql("CREATE TABLE zuse_rust_task_command_execution(workspace_id text NOT NULL,command_id text NOT NULL,state text NOT NULL,updated_at bigint NOT NULL,runtime_generation bigint NOT NULL DEFAULT 2,session_id text NOT NULL DEFAULT 'session-bob',PRIMARY KEY(workspace_id,command_id)); INSERT INTO zuse_rust_control_owners VALUES('workspace','ws-bob','rust',2,0)").execute(&pool).await.unwrap();
    let control = std::sync::Arc::new(control(pool.clone()));
    let now = 2_000_000;
    let grace = crate::runtime::activity::COALESCE_MS;
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=$1,last_activity_at=$2,next_action_at=$3 WHERE workspace_id='ws-bob'")
        .bind(config()).bind(now-600_000).bind(now-1).execute(&pool).await.unwrap();
    assert!(
        !control.idle_sleep_once(now).await.unwrap(),
        "coalesced input gets the full ten minutes"
    );
    let quiet = control.idle_ms + grace;
    assert_eq!(
        control.idle_sleep_due(now).await.unwrap(),
        Some(now - 600_000 + quiet),
        "the deadline is the instant admission becomes possible"
    );
    sqlx::query("UPDATE api_cloud_workspaces SET last_activity_at=1,next_action_at=0 WHERE workspace_id='ws-bob'").execute(&pool).await.unwrap();
    // Live turns of a runtime that renews its credential: no deadline at all.
    for state in ["starting", "running", "waiting-input"] {
        sqlx::query("INSERT INTO zuse_rust_task_command_execution VALUES('ws-bob','held',$1,1) ON CONFLICT(workspace_id,command_id) DO UPDATE SET state=excluded.state")
            .bind(state).execute(&pool).await.unwrap();
        assert!(
            !control.idle_sleep_once(now).await.unwrap(),
            "must not sleep {state}"
        );
        assert_eq!(
            control.idle_sleep_due(now).await.unwrap(),
            None,
            "a live command has no idle deadline ({state})"
        );
    }
    // A queued command blocks ordinary idle sleep; only the max-quiet-awake
    // backstop has a deadline for it.
    sqlx::query("UPDATE zuse_rust_task_command_execution SET state='queued'")
        .execute(&pool)
        .await
        .unwrap();
    assert!(!control.idle_sleep_once(now).await.unwrap());
    assert_eq!(
        control.idle_sleep_due(now).await.unwrap(),
        Some(1 + control.max_quiet_awake_ms()),
        "a queued command is held only until the backstop bound"
    );
    // outcome-unknown is terminal: it holds the computer for one idle window
    // from when it was recorded, like a completed turn, never indefinitely.
    sqlx::query(
        "UPDATE zuse_rust_task_command_execution SET state='outcome-unknown',updated_at=$1",
    )
    .bind(now - 1_000)
    .execute(&pool)
    .await
    .unwrap();
    assert!(
        !control.idle_sleep_once(now).await.unwrap(),
        "a fresh outcome-unknown still holds the idle window"
    );
    assert_eq!(
        control.idle_sleep_due(now).await.unwrap(),
        Some(now - 1_000 + quiet),
        "an outcome-unknown turn moves the deadline like any finished turn"
    );
    sqlx::query("UPDATE zuse_rust_task_command_execution SET state='completed',updated_at=$1")
        .bind(now - 300_000)
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        !control.idle_sleep_once(now).await.unwrap(),
        "upgraded API must notice recent completed work even with old workspace timestamp"
    );
    assert_eq!(
        control.idle_sleep_due(now).await.unwrap(),
        Some(now - 300_000 + quiet),
        "recent completed work moves the deadline"
    );
    assert!(
        !control
            .idle_sleep_once(now - 300_000 + quiet - 1)
            .await
            .unwrap()
    );
    sqlx::query("UPDATE zuse_rust_task_command_execution SET updated_at=1")
        .execute(&pool)
        .await
        .unwrap();
    // Every conversation on the computer counts: a turn in a second
    // conversation holds it although the first one finished long ago.
    sqlx::query("INSERT INTO zuse_rust_task_command_execution(workspace_id,command_id,state,updated_at,session_id) VALUES('ws-bob','second-conversation-turn','running',1,'second-conversation')").execute(&pool).await.unwrap();
    assert!(
        !control.idle_sleep_once(now).await.unwrap(),
        "a turn in another conversation holds the computer"
    );
    assert_eq!(
        control.idle_sleep_due(now).await.unwrap(),
        None,
        "a live turn in any conversation has no idle deadline"
    );
    sqlx::query(
        "DELETE FROM zuse_rust_task_command_execution WHERE command_id='second-conversation-turn'",
    )
    .execute(&pool)
    .await
    .unwrap();
    // A Zapper call has no execution row, yet until the computer answers it
    // the computer must stay awake: sleeping under it left the call waiting
    // for a computer nobody would wake (a pause that never finished).
    sqlx::query(
        "INSERT INTO zuse_rust_mailboxes(workspace_id) VALUES('ws-bob') ON CONFLICT DO NOTHING",
    )
    .execute(&pool)
    .await
    .unwrap();
    for state in ["accepted", "leased", "lease-expired-awaiting-fence"] {
        sqlx::query("INSERT INTO zuse_rust_mailbox_commands(workspace_id,command_id,workspace_sequence,revision,lane,fingerprint,envelope,envelope_bytes,state,accepted_at,updated_at) VALUES('ws-bob','pause-call',1,1,'zapper:team-bot','fingerprint',$1,64,$2,1,1) ON CONFLICT(workspace_id,command_id) DO UPDATE SET state=excluded.state")
            .bind(json!({"kind":zuse_protocol::zapper_relay::KIND}))
            .bind(state)
            .execute(&pool)
            .await
            .unwrap();
        assert!(
            !control.idle_sleep_once(now).await.unwrap(),
            "an unanswered Zapper call ({state}) holds the computer"
        );
        assert!(
            control
                .idle_sleep_due(now)
                .await
                .unwrap()
                .is_none_or(|at| at == 1 + control.max_quiet_awake_ms()),
            "an unanswered Zapper call has no idle deadline ({state})"
        );
    }
    // Answered, it no longer does; other mailbox commands never did.
    sqlx::query(
        "UPDATE zuse_rust_mailbox_commands SET state='applied' WHERE command_id='pause-call'",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO zuse_rust_mailbox_commands(workspace_id,command_id,workspace_sequence,revision,lane,fingerprint,envelope,envelope_bytes,state,accepted_at,updated_at) VALUES('ws-bob','other-command',2,2,'session:other','fingerprint','{\"kind\":\"messages.send\"}',64,'accepted',1,1)")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        control.idle_sleep_due(now).await.unwrap(),
        Some(1 + quiet),
        "an answered call no longer holds the computer"
    );
    sqlx::query("DELETE FROM zuse_rust_mailbox_commands")
        .execute(&pool)
        .await
        .unwrap();
    for patch in [
        json!({"runtimeReleaseChangeRequested":true}),
        json!({"runtimeActivation":{"phase":"preparing"}}),
        json!({"rustRecreation":{"operationId":"recreate","phase":"capturing"}}),
        json!({"rustStorageEnrollment":null}),
    ] {
        let mut row = config();
        for (key, value) in patch.as_object().unwrap() {
            row[key] = value.clone();
        }
        sqlx::query(
            "UPDATE api_cloud_workspaces SET request_config=$1 WHERE workspace_id='ws-bob'",
        )
        .bind(row)
        .execute(&pool)
        .await
        .unwrap();
        assert!(
            !control.idle_sleep_once(now).await.unwrap(),
            "unsupported/repairing computers must not block or be paused"
        );
        assert!(
            control
                .idle_sleep_due(now)
                .await
                .unwrap()
                .is_none_or(|at| at == 1 + control.max_quiet_awake_ms()),
            "ineligible computers never produce a past-due deadline, only the backstop bound"
        );
    }
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=$1,state='setup' WHERE workspace_id='ws-bob'").bind(config()).execute(&pool).await.unwrap();
    assert!(
        !control.idle_sleep_once(now).await.unwrap(),
        "failed preparation is a separate recovery path"
    );
    sqlx::query("UPDATE api_cloud_workspaces SET state='ready' WHERE workspace_id='ws-bob'")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE zuse_rust_control_owners SET generation=3 WHERE resource_id='ws-bob'")
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        !control.idle_sleep_once(now).await.unwrap(),
        "generation fence"
    );
    sqlx::query("UPDATE zuse_rust_control_owners SET generation=2 WHERE resource_id='ws-bob'")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO api_cloud_workspace_launch_intents VALUES('ws-bob','user-bob','chat-bob','session-bob','turn','launch','synthetic',999999999,0)").execute(&pool).await.unwrap();
    assert!(
        !control.idle_sleep_once(now).await.unwrap(),
        "launch must finish first"
    );
    assert_eq!(
        control.idle_sleep_due(now).await.unwrap(),
        Some(1 + control.max_quiet_awake_ms()),
        "a launch that never finishes is held only until the backstop bound"
    );
    sqlx::query("DELETE FROM api_cloud_workspace_launch_intents")
        .execute(&pool)
        .await
        .unwrap();
    // A meaningful request wins the workspace lock before idle admission.
    let mut held = pool.begin().await.unwrap();
    locking::workspace(&mut held, "ws-bob", true).await.unwrap();
    let pending = {
        let control = control.clone();
        tokio::spawn(async move { control.idle_sleep_once(now).await })
    };
    let mut blocked = false;
    for _ in 0..200 {
        blocked=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE pid<>pg_backend_pid() AND wait_event_type='Lock' AND query LIKE 'WITH authority AS MATERIALIZED%')").fetch_one(&admin).await.unwrap();
        if blocked {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(
        blocked,
        "observe actual database lock race rather than assuming scheduling order"
    );
    sqlx::query("UPDATE api_cloud_workspaces SET last_activity_at=$1 WHERE workspace_id='ws-bob'")
        .bind(now)
        .execute(&mut *held)
        .await
        .unwrap();
    held.commit().await.unwrap();
    assert!(
        !pending.await.unwrap().unwrap(),
        "locked recheck must honor concurrent activity"
    );
    sqlx::query("UPDATE api_cloud_workspaces SET last_activity_at=1 WHERE workspace_id='ws-bob'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        control.idle_sleep_due(now).await.unwrap(),
        Some(quiet + 1),
        "past due: admission runs now"
    );
    let (a, b) = tokio::join!(control.idle_sleep_once(now), control.idle_sleep_once(now));
    assert_eq!(
        usize::from(a.unwrap()) + usize::from(b.unwrap()),
        1,
        "two workers must admit one pause"
    );
    let row: Value = sqlx::query_scalar(
        "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id='ws-bob'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(row["state"], "pausing");
    assert_eq!(row["desired_state"], "paused");
    assert_eq!(
        row["request_config"]["rustLifecycleOperation"]["reason"],
        "idle-timeout"
    );
    assert!(!control.idle_sleep_once(now).await.unwrap());
    assert_eq!(
        control.idle_sleep_due(now).await.unwrap(),
        Some(now + control.max_quiet_awake_ms()),
        "a pausing computer has only the backstop deadline of its operation"
    );
    let counts:(i64,i64)=sqlx::query_as("SELECT (SELECT count(*)FROM zuse_rust_lifecycle_operations),(SELECT count(*)FROM zuse_rust_jobs WHERE kind='workspace-lifecycle')").fetch_one(&pool).await.unwrap();
    assert_eq!(counts, (1, 1));
    // Memory resume may keep the same generation and last activity. A new
    // ready deadline still represents a new, independently idempotent cycle.
    let resumed = now + 600_000;
    sqlx::query("UPDATE api_cloud_workspaces SET state='ready',desired_state='ready',request_config=$1,next_action_at=$2 WHERE workspace_id='ws-bob'").bind(config()).bind(resumed).execute(&pool).await.unwrap();
    assert!(control.idle_sleep_once(resumed + grace).await.unwrap());
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM zuse_rust_lifecycle_operations")
            .fetch_one(&pool)
            .await
            .unwrap(),
        2
    );
    // Billing holds must pause active work, regardless of recent activity.
    // A member's own monthly limit pauses only that member's computers.
    sqlx::raw_sql("CREATE TABLE api_cloud_billing_periods(period_id text,account_id text,period_start bigint,period_end bigint,usage_hold boolean NOT NULL DEFAULT false); INSERT INTO api_cloud_billing_periods VALUES('p-bob','user-bob',0,999999999,false); CREATE TABLE api_cloud_member_usage(period_id text,membership_id text,held boolean); INSERT INTO api_cloud_member_usage VALUES('p-bob','om_other',true);").execute(&pool).await.unwrap();
    let mut owned = config();
    owned["sharingPolicy"] =
        serde_json::json!({"creatorSubject":"bob","creatorMembershipId":"om_bob"});
    sqlx::query("UPDATE api_cloud_workspaces SET state='ready',desired_state='ready',request_config=$1,last_activity_at=$2,next_action_at=$3 WHERE workspace_id='ws-bob'").bind(owned).bind(resumed+grace).bind(resumed+grace+600_000).execute(&pool).await.unwrap();
    sqlx::query("UPDATE zuse_rust_task_command_execution SET state='running'")
        .execute(&pool)
        .await
        .unwrap();
    assert!(!control.idle_sleep_once(resumed + grace).await.unwrap());
    assert_eq!(
        control.idle_sleep_due(resumed + grace).await.unwrap(),
        None,
        "busy and only another member held: nothing to schedule"
    );
    sqlx::query("INSERT INTO api_cloud_member_usage VALUES('p-bob','om_bob',true)")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        control.idle_sleep_due(resumed + grace).await.unwrap(),
        Some(resumed + grace),
        "a held member's computers are due even before their idle deadline"
    );
    assert!(control.idle_sleep_once(resumed + grace).await.unwrap());
    let reason:String=sqlx::query_scalar("SELECT request_config->'rustLifecycleOperation'->>'reason' FROM api_cloud_workspaces WHERE workspace_id='ws-bob'").fetch_one(&pool).await.unwrap();
    assert_eq!(reason, "member-limit");
    let mut tx = pool.begin().await.unwrap();
    let (mut row, _, _) = locking::workspace(&mut tx, "ws-bob", true).await.unwrap();
    let operation = row["request_config"]["rustLifecycleOperation"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    progress(
        &mut row["request_config"],
        &operation,
        Action::Pause,
        "paused",
    );
    row["state"] = serde_json::json!("paused");
    let view = crate::store::Workspace { row }.public();
    assert_eq!(view["pauseReason"], "member-limit");
    tx.rollback().await.unwrap();
    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
}

/// Background work holds a computer awake with no turn running, its end
/// gives it a full idle window, and work that stops showing progress no
/// longer holds it: it sleeps with that reason, which the app shows.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn background_work_holds_idle_sleep_within_its_bounds() {
    use crate::runtime::background_work::{Bounds, STALLED_REASON};
    use zuse_protocol::cloud_task_commands::BackgroundWork;
    let url = std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap();
    assert!(matches!(
        reqwest::Url::parse(&url).unwrap().host_str(),
        Some("127.0.0.1" | "localhost" | "::1")
    ));
    let admin = PgPool::connect(&url).await.unwrap();
    let schema = format!("idle_bg_{}", uuid::Uuid::new_v4().simple());
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&admin)
        .await
        .unwrap();
    let scope = schema.clone();
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(5)
        .after_connect(move |connection, _| {
            let scope = scope.clone();
            Box::pin(async move {
                sqlx::query(&format!("SET search_path={scope}"))
                    .execute(connection)
                    .await?;
                Ok(())
            })
        })
        .connect(&url)
        .await
        .unwrap();
    for ddl in [
        include_str!("../../../../tests/fixtures/legacy-catalog.sql"),
        jobs::MIGRATION,
        MIGRATION,
        include_str!("../../../../migrations/0012_provider_receipts.sql"),
        crate::runtime::mailbox::MIGRATION,
    ] {
        sqlx::raw_sql(ddl).execute(&pool).await.unwrap();
    }
    sqlx::raw_sql("CREATE TABLE zuse_rust_task_command_execution(workspace_id text NOT NULL,command_id text NOT NULL,state text NOT NULL,updated_at bigint NOT NULL,runtime_generation bigint NOT NULL DEFAULT 2,session_id text NOT NULL DEFAULT 'session-bob',PRIMARY KEY(workspace_id,command_id)); INSERT INTO zuse_rust_control_owners VALUES('workspace','ws-bob','rust',2,0)").execute(&pool).await.unwrap();
    let control = control(pool.clone());
    let bounds = Bounds::current();
    let quiet = control.idle_ms + crate::runtime::activity::COALESCE_MS;
    let report = |tasks, quiet_ms| BackgroundWork {
        storage_incarnation_id: "retained-disk".into(),
        tasks,
        quiet_ms,
    };
    let row = || async {
        sqlx::query_scalar::<_, Value>(
            "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id='ws-bob'",
        )
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    // The turn finished long ago; only background agents still run.
    let start = 10_000_000;
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=$1,last_activity_at=$2,next_action_at=0,runtime_credential_hash=$3 WHERE workspace_id='ws-bob'")
        .bind(config()).bind(start - quiet - 1).bind(hash("runtime-credential")).execute(&pool).await.unwrap();
    sqlx::query(
        "INSERT INTO zuse_rust_task_command_execution VALUES('ws-bob','turn','completed',$1)",
    )
    .bind(start - quiet - 1)
    .execute(&pool)
    .await
    .unwrap();
    let answer = control
        .background_work_report("ws-bob", "runtime-credential", &report(6, 0), start)
        .await
        .unwrap();
    assert_eq!(answer["held"], true);
    // An hour of background work with progress every few minutes: awake.
    let mut now = start;
    while now < start + 60 * 60 * 1000 {
        now += 60_000;
        control
            .background_work_report("ws-bob", "runtime-credential", &report(6, 90_000), now)
            .await
            .unwrap();
        assert!(
            !control.idle_sleep_once(now).await.unwrap(),
            "background work keeps the computer awake at {now}"
        );
    }
    assert_eq!(
        control.idle_sleep_due(now).await.unwrap(),
        Some(now - 90_000 + bounds.stall_ms),
        "held until its progress would go stale"
    );
    assert_eq!(
        row().await["request_config"]["rustBackgroundWork"]["since"],
        start
    );
    // The work ends: a full idle window follows, then the computer sleeps.
    let ended = now + 60_000;
    let answer = control
        .background_work_report("ws-bob", "runtime-credential", &report(0, 0), ended)
        .await
        .unwrap();
    assert_eq!(answer["held"], false);
    assert!(row().await["request_config"]["rustBackgroundWork"].is_null());
    assert!(!control.idle_sleep_once(ended + quiet - 1).await.unwrap());
    assert!(control.idle_sleep_once(ended + quiet).await.unwrap());
    let slept = row().await;
    assert_eq!(slept["state"], "pausing");
    assert_eq!(
        slept["request_config"]["rustLifecycleOperation"]["reason"],
        "idle-timeout"
    );
    // A second computer life: background work that keeps reporting but never
    // shows progress stops holding it after the stall bound, and sleeps with
    // that reason.
    sqlx::query("DELETE FROM zuse_rust_lifecycle_operations")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE api_cloud_workspaces SET state='ready',desired_state='ready',status_code='ready',request_config=$1,last_activity_at=$2,next_action_at=0 WHERE workspace_id='ws-bob'")
        .bind(config()).bind(start).execute(&pool).await.unwrap();
    let stuck = start + quiet;
    control
        .background_work_report("ws-bob", "runtime-credential", &report(1, 0), stuck)
        .await
        .unwrap();
    let mut now = stuck;
    while now < stuck + bounds.stall_ms - 60_000 {
        now += 60_000;
        control
            .background_work_report("ws-bob", "runtime-credential", &report(1, now - stuck), now)
            .await
            .unwrap();
        assert!(!control.idle_sleep_once(now).await.unwrap());
    }
    let past = stuck + bounds.stall_ms;
    assert_eq!(control.idle_sleep_due(now).await.unwrap(), Some(past));
    assert!(control.idle_sleep_once(past).await.unwrap());
    let slept = row().await;
    assert_eq!(slept["state"], "pausing");
    assert_eq!(
        slept["request_config"]["rustLifecycleOperation"]["reason"],
        STALLED_REASON
    );
    // The app reads why it slept.
    let card = crate::store::Workspace { row: slept.clone() }.public();
    assert_eq!(card["pauseReason"], STALLED_REASON);
    pool.close().await;
    sqlx::query(&format!("DROP SCHEMA {schema} CASCADE"))
        .execute(&admin)
        .await
        .unwrap();
    admin.close().await;
}
