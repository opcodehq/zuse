//! Turn liveness deadline against real sealed admission, runtime lease and
//! authenticated progress (production audit 2026-12-02: turns stayed
//! "running" for 4.9 h and 17.8 h and held their queues).
//!
//! - an older computer (no liveness capability) is never judged;
//! - heartbeats (same-state progress with the next revision, as during a long
//!   tool call) keep a turn alive however long it runs;
//! - silence past the window fails the turn as `stalled`, apps read the class,
//!   and the conversation's queued message is delivered;
//! - a late report cannot reopen the stalled turn.
use super::interrupts::{access, lease, online};
use super::*;
use std::sync::Arc;
use zuse_protocol::cloud_task_commands::{self as w, ExecutionState, Progress};

const WINDOW: i64 = crate::runtime::lifecycle::liveness::TURN_LIVENESS_DEFAULT_MS;
const MINUTE: i64 = 60_000;

pub(super) async fn exercise<F: Fn(&str) -> Value>(
    control: &Arc<RuntimeControl>,
    pool: &PgPool,
    now: i64,
    prepare: &F,
) {
    let id = "turn-liveness";
    let session = format!("session-{id}");
    sqlx::query_scalar::<_, Value>(WRITE_V2.as_str())
        .bind(prepare(id))
        .fetch_one(pool)
        .await
        .unwrap();
    online(pool, id, now).await;
    let page = control
        .command_lease(id, "stop-runtime-fixture", &lease(id, false), now)
        .await
        .unwrap();
    let launch = page
        .leases
        .iter()
        .find(|v| v.command.kind == "zuse.session.run")
        .expect("the launch Run is delivered");
    let command = launch.command.command_id.clone();
    let report = |revision, state| Progress {
        command_id: command.clone(),
        fingerprint: launch.command.fingerprint.clone(),
        storage_incarnation_id: format!("disk:{id}"),
        revision,
        state,
        turn_id: Some("liveness-turn".into()),
        error_code: None,
    };
    for (revision, state) in [(1, ExecutionState::Starting), (2, ExecutionState::Running)] {
        control
            .task_command_progress(id, "stop-runtime-fixture", &report(revision, state), now)
            .await
            .unwrap();
    }
    let queued: w::Request = serde_json::from_value(json!({"commandId":"liveness-follow-up","sessionId":session,"action":{"type":"queue","queueId":"liveness-q","messageId":"mid:liveness-q","input":{"text":"then run the tests"},"holdForTurnEnd":true}})).unwrap();
    control
        .task_command_submit(id, &access(), queued, now)
        .await
        .unwrap();
    let execution = || async {
        sqlx::query_as::<_, (String, Option<String>)>(
            "SELECT state,error_code FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND command_id=$2",
        )
        .bind(id)
        .bind(&command)
        .fetch_one(pool)
        .await
        .unwrap()
    };
    let queue_state = || async {
        sqlx::query_scalar::<_, String>(
            "SELECT state FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND queue_id='liveness-q'",
        )
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
    };

    // A computer that sends no heartbeat is never judged by them.
    assert_eq!(
        control
            .stall_silent_turns(now + 10 * WINDOW, WINDOW)
            .await
            .unwrap(),
        0
    );
    assert_eq!(execution().await.0, "running");
    // The runtime renews its credential throughout (the turn below runs
    // longer than one credential lifetime).
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{runtimeBootstrapReceipt,capabilities}',$2)||jsonb_build_object('runtimeCredentialExpiresAtMs',$3::bigint) WHERE workspace_id=$1")
        .bind(id).bind(json!([w::CAPABILITY, w::LIVENESS_CAPABILITY])).bind(now + 86_400_000).execute(pool).await.unwrap();
    assert_eq!(
        control.turn_liveness_due().await.unwrap(),
        Some(now + WINDOW),
        "the worker wakes when the turn would stall"
    );

    // A long tool call: heartbeats every minute for an hour keep it alive.
    let mut revision = 2;
    let mut at = now;
    for _ in 0..60 {
        at += MINUTE;
        revision += 1;
        control
            .task_command_progress(
                id,
                "stop-runtime-fixture",
                &report(revision, ExecutionState::Running),
                at,
            )
            .await
            .unwrap();
        assert_eq!(control.stall_silent_turns(at, WINDOW).await.unwrap(), 0);
    }
    assert_eq!(execution().await.0, "running");
    assert!(control.work_task_drain_for(id, at).await.unwrap());
    assert_eq!(queue_state().await, "queued", "held while the turn runs");
    let queue_error = || async {
        control
            .task_command_queue(id, &access(), &session)
            .await
            .unwrap()["queueError"]
            .clone()
    };
    assert_eq!(
        queue_error().await,
        Value::Null,
        "a running turn needs no reason"
    );
    // A paused queue says so; resuming clears the reason.
    let pause = |cid: &str, paused: bool| -> w::Request {
        serde_json::from_value(json!({"commandId":cid,"sessionId":session,"action":{"type":"pause-queue","paused":paused}})).unwrap()
    };
    control
        .task_command_submit(id, &access(), pause("liveness-pause", true), at)
        .await
        .unwrap();
    assert!(control.work_task_drain_for(id, at).await.unwrap());
    assert_eq!(queue_error().await, json!(w::QUEUE_PAUSED));
    control
        .task_command_submit(id, &access(), pause("liveness-resume", false), at)
        .await
        .unwrap();
    assert!(control.work_task_drain_for(id, at).await.unwrap());
    assert_eq!(queue_error().await, Value::Null);

    // Then nothing: just inside the window it still runs; past it, it stalls.
    assert_eq!(
        control
            .stall_silent_turns(at + WINDOW - 1, WINDOW)
            .await
            .unwrap(),
        0
    );
    let stalled_at = at + WINDOW;
    assert_eq!(
        control
            .stall_silent_turns(stalled_at, WINDOW)
            .await
            .unwrap(),
        1
    );
    assert_eq!(execution().await, ("failed".into(), Some("stalled".into())));
    let history = control
        .task_history(&access(), id, &session, None)
        .await
        .unwrap();
    let row = history["commandAdmissions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["commandId"] == command.as_str())
        .unwrap()
        .clone();
    assert_eq!(row["executionState"], "failed");
    assert_eq!(row["failureClass"], "stalled");
    assert_eq!(control.turn_liveness_due().await.unwrap(), None);

    // The queue moves on by itself: the follow-up is delivered.
    sqlx::query("UPDATE zuse_rust_mailbox_commands SET state='applied' WHERE workspace_id=$1 AND command_id=$2").bind(id).bind(&command).execute(pool).await.unwrap();
    assert!(
        control
            .work_task_drain_for(id, stalled_at + 1)
            .await
            .unwrap()
    );
    assert_eq!(queue_state().await, "claimed");

    // A late heartbeat from a revived runtime cannot reopen it.
    let late = control
        .task_command_progress(
            id,
            "stop-runtime-fixture",
            &report(revision + 1, ExecutionState::Running),
            stalled_at + 2,
        )
        .await
        .unwrap();
    assert_eq!(late["terminal"], true);
    assert_eq!(late["state"], "failed");
}
