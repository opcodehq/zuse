//! An Intern's finished thread gives its computer back two days after it went
//! to sleep, and its Intern's next message brings it back. Real PG under the
//! restricted role.
use super::asset_release::{Fixture, SESSION, WS, access, fixture_as};
use super::send_wake::{enrolled, lifecycle_op, row};
use super::*;
use zuse_protocol::cloud_orchestration::{Action, Request};

const WORKER: &str = "worker-computer";
const HOUR: i64 = 3_600_000;
const DAYS_2: i64 = 48 * HOUR;

/// `WS` is the Intern's computer; `WORKER` ran its thread and fell asleep `now`.
async fn a_thread_asleep() -> Fixture {
    let setup = concat!(
        include_str!("../../../../migrations/0062_automations.sql"),
        include_str!("../../../../migrations/0094_zapper_threads.sql"),
        include_str!("../../../../migrations/0098_drive_cleanup_and_thread_delivery.sql")
    );
    let f = fixture_as(&[], &access(), json!({}), setup).await;
    for (table, own) in [
        (
            "api_cloud_workspaces",
            json!({"workspace_id":WORKER,"chat_id":"chat-worker","idempotency_key":"key:worker","branch":"task/worker","provider_sandbox_id":"worker-machine"}),
        ),
        (
            "zuse_rust_control_owners",
            json!({"resource_id":WORKER,"resource_kind":"workspace"}),
        ),
        (
            "zuse_rust_task_command_policies",
            json!({"workspace_id":WORKER}),
        ),
        (
            "zuse_rust_task_command_sessions",
            json!({"workspace_id":WORKER}),
        ),
        (
            "zuse_rust_task_command_execution",
            json!({"workspace_id":WORKER}),
        ),
    ] {
        let key = if table == "zuse_rust_control_owners" {
            "resource_id"
        } else {
            "workspace_id"
        };
        sqlx::query(&format!("INSERT INTO {table} SELECT (jsonb_populate_record(NULL::{table},to_jsonb(t)||$2)).* FROM {table} t WHERE t.{key}=$1"))
            .bind(WS).bind(own).execute(&f.pool).await.unwrap();
    }
    sqlx::query("INSERT INTO zuse_rust_zapper_threads(child_workspace,parent_workspace,coordinator_chat,zapper_id,worker_chat,name,initial_delivery,created_at) VALUES($1,$2,$3,'release','zapper-worker-1','Fix login','delegate-1',0)")
        .bind(WORKER).bind(WS).bind(SESSION).execute(&f.pool).await.unwrap();
    asleep(&f, "first", f.now).await;
    f
}

/// `WORKER` fell asleep at `at`.
async fn asleep(f: &Fixture, name: &str, at: i64) {
    let op = format!("pause-{name}");
    lifecycle_op(&f.pool, WORKER, &op, "pause", "paused", at).await;
    enrolled(
        &f.pool,
        WORKER,
        "paused",
        "paused",
        json!({
            "rustLifecycleOperation":{"id":op,"action":"pause","phase":"paused"},
            "runtimeBootstrapReceipt":{"workspaceId":WORKER,"generation":1,"gatewayEpoch":1},
        }),
    )
    .await;
}

async fn sql(f: &Fixture, statement: &str) {
    sqlx::raw_sql(statement).execute(&f.pool).await.unwrap();
}

async fn state(f: &Fixture) -> String {
    let row = row(&f.pool, WORKER).await;
    assert_eq!(row["state"], row["desired_state"]);
    row["state"].as_str().unwrap().to_owned()
}

/// The Intern sends its thread a follow-up.
async fn follow_up(f: &Fixture, command: &str, at: i64) -> Result<(), &'static str> {
    let request: Request = serde_json::from_value(json!({"workspaceId":WORKER,"action":{"type":"submit","request":{"commandId":command,"sessionId":"zapper-worker-1","action":{"type":"queue","queueId":command,"messageId":format!("{command}-message"),"input":{"text":"One more thing"}}}}})).unwrap();
    assert!(matches!(request.action, Action::Submit { .. }));
    f.control
        .orchestration_authorize(WS, "runtime-fixture", SESSION, &request, at)
        .await
        .map(|_| ())
        .map_err(|error| error.code)
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_finished_thread_gives_its_computer_back_and_its_interns_message_returns_it() {
    // A thread that can't be archived is only logged: a failure here says why.
    let _ = tracing_subscriber::fmt().with_test_writer().try_init();
    let f = a_thread_asleep().await;
    // The Intern's credential is short-lived; this test looks two days ahead.
    sqlx::query(
        "UPDATE api_cloud_workspaces SET request_config=request_config||$2 WHERE workspace_id=$1",
    )
    .bind(WS)
    .bind(json!({"runtimeCredentialExpiresAtMs":f.now + 10 * DAYS_2}))
    .execute(&f.pool)
    .await
    .unwrap();
    let due = f.now + DAYS_2;
    let archive = |at: i64| f.control.archive_finished_threads(at);
    assert_eq!(archive(due - 1).await.unwrap(), 0, "not two days yet");

    // Each of these means that something is left to do.
    for (left, does, undoes) in [
        (
            "its Intern was not told yet",
            "INSERT INTO zuse_rust_zapper_thread_reports(child_workspace,command_id,state,created_at,due_at) VALUES('worker-computer','c:completed','completed',0,0)",
            "DELETE FROM zuse_rust_zapper_thread_reports",
        ),
        (
            "a question waits for an answer",
            "UPDATE zuse_rust_task_command_execution SET state='waiting-input' WHERE workspace_id='worker-computer'",
            "UPDATE zuse_rust_task_command_execution SET state='completed' WHERE workspace_id='worker-computer'",
        ),
        (
            "an automation starts there",
            "INSERT INTO zuse_rust_automation_registrations(workspace_id,automation_id,account_id,revision,enabled,sealed,cursors,updated_at) VALUES('worker-computer','a','owner',1,true,'','{}',0)",
            "DELETE FROM zuse_rust_automation_registrations",
        ),
        (
            "it is no Intern's thread",
            "UPDATE zuse_rust_zapper_threads SET child_workspace=parent_workspace",
            "UPDATE zuse_rust_zapper_threads SET child_workspace='worker-computer'",
        ),
    ] {
        sql(&f, does).await;
        assert_eq!(archive(due).await.unwrap(), 0, "{left}");
        assert_eq!(state(&f).await, "paused", "{left}");
        sql(&f, undoes).await;
    }

    // Somebody opened it a day in: two days count from when it slept again.
    asleep(&f, "second", f.now + 24 * HOUR).await;
    assert_eq!(archive(due).await.unwrap(), 0, "used since");
    let due = due + 24 * HOUR;
    assert_eq!(archive(due).await.unwrap(), 1);
    assert_eq!(state(&f).await, "archived");
    let archived = row(&f.pool, WORKER).await;
    assert_eq!(
        (
            &archived["archive_requested_at"],
            &archived["archive_delete_at"]
        ),
        (&json!(due), &json!(due)),
        "backed up and deleted at once, not a day later"
    );
    assert_eq!(archive(due).await.unwrap(), 0, "once");
    assert_eq!(row(&f.pool, WS).await["state"], "ready", "the Intern's own");

    // Its Intern goes on with it, and it rests two days again.
    assert_eq!(follow_up(&f, "go-on", due + HOUR).await, Ok(()));
    assert_eq!(state(&f).await, "paused");
    assert!(row(&f.pool, WORKER).await["archive_delete_at"].is_null());
    assert_eq!(archive(due + 2 * HOUR).await.unwrap(), 0);

    // An archive that is a person's or the Intern's own stays one.
    f.control
        .lifecycle_action(
            WORKER,
            &access(),
            zuse_protocol::cloud_lifecycle::Action::Archive,
            Some("by-hand"),
            due + 3 * HOUR,
        )
        .await
        .unwrap();
    assert_eq!(
        follow_up(&f, "refused", due + 4 * HOUR).await,
        Err("cloud_workspace_unavailable")
    );
    assert_eq!(state(&f).await, "archived");
    f.close().await;
}
