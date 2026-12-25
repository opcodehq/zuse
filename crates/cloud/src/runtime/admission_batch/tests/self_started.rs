//! A turn its computer started itself ends like any turn when nobody reports
//! its end: silent past the liveness window, or lost with its computer. The
//! server never runs it again, and what waits behind it goes on.
use super::asset_release::{DISK, Fixture, WS, access};
use super::message_record::{
    attempt, awake, count, drain, idle, lease, queue, restarted, send, sleep, stored,
};
use super::*;
use zuse_protocol::cloud_task_commands::{self as w, ExecutionState as E};
use zuse_protocol::messages::{MessageRecord, MessageState as S, ReadQuery};

const CHAT: &str = "automation-chat";
const RUN: &str = "automation-command:run-1";
const MESSAGE: &str = "automation-message:run-1";
/// The default liveness window (`lifecycle/liveness.rs`).
const WINDOW: i64 = crate::runtime::lifecycle::liveness::TURN_LIVENESS_DEFAULT_MS;

/// The computer tells of its turn and reports it running, nothing done yet:
/// what the server would run again by itself, were it a message it accepted.
async fn running(f: &Fixture, now: i64) {
    let turn: crate::runtime::messages::SelfStarted = serde_json::from_value(json!({
        "commandId":RUN,"sessionId":CHAT,"messageId":MESSAGE,"automationId":"automation-1",
        "text":"Sweep the inbox","fingerprint":"self-started","storageIncarnationId":DISK}))
    .unwrap();
    f.control
        .self_started_turn(WS, "runtime-fixture", &turn, now)
        .await
        .unwrap();
    for (revision, state) in [(1, E::Starting), (2, E::Running)] {
        says(f, revision, state, None, now).await.unwrap();
    }
}
async fn says(
    f: &Fixture,
    revision: i64,
    state: E,
    code: Option<&str>,
    now: i64,
) -> Result<Value, ApiError> {
    let report = w::Progress {
        command_id: RUN.into(),
        fingerprint: "self-started".into(),
        storage_incarnation_id: DISK.into(),
        revision,
        state,
        turn_id: None,
        error_code: code.map(str::to_owned),
        acted: Some(false),
    };
    f.control
        .task_command_progress(WS, "runtime-fixture", &report, now)
        .await
}
/// A person's message to the same conversation, which waits for the turn.
async fn waits_behind(f: &Fixture, now: i64) {
    let request = w::Request {
        session_id: CHAT.into(),
        ..queue("waits", "And then?")
    };
    send(f, request, now).await.unwrap();
    drain(f, now).await;
    assert_eq!(stored(f, "waits").await["state"], "queued");
    assert!(attempt(f, "waits:1").await.is_null(), "it waits");
}
async fn record(f: &Fixture) -> MessageRecord {
    let read = f
        .control
        .message_records(WS, &access(), CHAT, &ReadQuery::default())
        .await
        .unwrap();
    read.records
        .into_iter()
        .find(|record| record.message_id == MESSAGE)
        .expect("the turn has a record")
}
/// The turn is over as `state` with `code`, it is still its one attempt, and
/// the server has sent nothing for it.
async fn ended_once(f: &Fixture, state: &str, code: &str, shown: S, case: &str) {
    let ended = attempt(f, RUN).await;
    assert_eq!(
        (&ended["state"], &ended["error_code"]),
        (&json!(state), &json!(code)),
        "{case}"
    );
    assert!(!ended["finished_at"].is_null(), "{case}");
    let row = stored(f, MESSAGE).await;
    assert_eq!(
        (&row["state"], &row["attempt"], &row["claimed_command_id"]),
        (&json!("claimed"), &json!(1), &json!(RUN)),
        "{case}: not run again"
    );
    assert_eq!(count(f, "SELECT count(*) FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND message_id='automation-message:run-1'").await, 1, "{case}");
    assert_eq!(count(f, "SELECT count(*) FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND command_id LIKE 'automation-%'").await, 0, "{case}: no command is sent for it");
    let record = record(f).await;
    assert_eq!((record.state, record.attempt), (shown, 1), "{case}");
    assert!(!record.can_retry, "{case}");
}
async fn wakes(f: &Fixture) -> i64 {
    count(f, "SELECT count(*) FROM zuse_rust_lifecycle_operations WHERE workspace_id=$1 AND action='resume'").await
}

/// The bound on a turn nobody ends is the liveness window: one that reports
/// (a heartbeat a minute) goes on, one that goes silent fails as `stalled`.
/// The turn the computer started itself is under it like any other, and the
/// message that waited behind it is sent.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_self_started_turn_that_goes_silent_ends_and_frees_its_conversation() {
    let f = idle().await;
    restarted(&f, 1, true).await;
    awake(&f).await;
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{runtimeBootstrapReceipt,capabilities}',$2) WHERE workspace_id=$1")
        .bind(WS).bind(json!([w::MESSAGE_LIFECYCLE_CAPABILITY, w::LIVENESS_CAPABILITY])).execute(&f.pool).await.unwrap();
    let mut now = f.now + 1;
    running(&f, now).await;
    waits_behind(&f, now).await;

    // Heartbeats carry it past the window.
    for revision in 3..=5 {
        now += WINDOW / 2;
        says(&f, revision, E::Running, None, now).await.unwrap();
        assert_eq!(f.control.stall_silent_turns(now, WINDOW).await.unwrap(), 0);
    }
    assert_eq!(attempt(&f, RUN).await["state"], "running");
    // Then nothing: it holds its conversation until the window is over.
    assert_eq!(
        f.control
            .stall_silent_turns(now + WINDOW - 1, WINDOW)
            .await
            .unwrap(),
        0
    );
    assert_eq!(stored(&f, "waits").await["state"], "queued");
    now += WINDOW + 1;
    assert_eq!(f.control.stall_silent_turns(now, WINDOW).await.unwrap(), 1);
    ended_once(&f, "failed", "stalled", S::Failed, "stalled").await;

    // What waited is sent, and the turn is not: not now, not later.
    drain(&f, now + 1).await;
    let next = stored(&f, "waits").await;
    assert_eq!(
        (&next["state"], &next["claimed_command_id"]),
        (&json!("claimed"), &json!("waits:1"))
    );
    let leased = lease(&f, now + 2).await;
    assert_eq!(leased.len(), 1);
    assert_eq!(leased[0].command.command_id, "waits:1");
    // A late report does not reopen it.
    let _ = says(&f, 6, E::Running, None, now + 3).await;
    drain(&f, now + 400_000).await;
    ended_once(&f, "failed", "stalled", S::Failed, "later").await;
    f.close().await;
}

/// Each way the server learns, without the turn's own end, that its computer
/// is gone: the turn ends there, is never run again though it had done
/// nothing (any other message would be), and what waited behind it goes on.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_self_started_turn_lost_with_its_computer_ends_and_is_never_run_again() {
    const LOST: &str = "runtime-process-lost";
    const REPLACED: &str = "runtime-execution-replaced";
    for (case, code, waiting) in [
        // Its runtime says so: the process under the turn died.
        ("reported", LOST, true),
        // A runtime from before kept messages started in its place.
        ("restarted", REPLACED, true),
        // The computer was rebuilt on another disk.
        ("another-disk", REPLACED, true),
        // Its runtime went away and the computer was put to sleep.
        ("forced-sleep", LOST, true),
        ("forced-sleep-alone", LOST, false),
        // What an archive, and a sleep with no runtime, settle its turns by.
        ("archived", LOST, false),
    ] {
        let mut f = idle().await;
        std::sync::Arc::get_mut(&mut f.control)
            .unwrap()
            .creation_accounts = vec!["user-test".to_owned()].into();
        restarted(&f, 1, true).await;
        let mut now = f.now + 1;
        running(&f, now).await;
        if waiting {
            waits_behind(&f, now).await;
        }
        let resumes = wakes(&f).await;
        match case {
            "reported" => {
                says(&f, 3, E::OutcomeUnknown, Some(LOST), now + 1)
                    .await
                    .unwrap();
            }
            "restarted" => {
                restarted(&f, 2, false).await;
                lease(&f, now + 1).await;
            }
            "another-disk" => {
                sqlx::query("UPDATE zuse_rust_task_command_execution SET storage_incarnation_id='disk:before' WHERE workspace_id=$1 AND command_id=$2")
                    .bind(WS).bind(RUN).execute(&f.pool).await.unwrap();
                restarted(&f, 2, true).await;
                lease(&f, now + 1).await;
            }
            "archived" => {
                let row: Value = sqlx::query_scalar(
                    "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id=$1",
                )
                .bind(WS)
                .fetch_one(&f.pool)
                .await
                .unwrap();
                let mut tx = f.pool.begin().await.unwrap();
                let lost = crate::runtime::lifecycle::backstop::settle_lost_turns_tx(
                    &mut tx,
                    &row,
                    crate::runtime::messages::transitions::Lost::ProcessGone,
                    now + 1,
                )
                .await
                .unwrap();
                tx.commit().await.unwrap();
                assert_eq!(lost, [RUN]);
            }
            _ => {
                // Its runtime never renewed its credential.
                now = f.now + 3_600_000 + 600_000;
                assert!(f.control.backstop_sleep_once(now).await.unwrap(), "{case}");
                sqlx::query("UPDATE zuse_rust_lifecycle_operations SET phase='paused' WHERE workspace_id=$1")
                    .bind(WS).execute(&f.pool).await.unwrap();
                let op: String = sqlx::query_scalar(
                    "SELECT operation_id FROM zuse_rust_lifecycle_operations WHERE workspace_id=$1",
                )
                .bind(WS)
                .fetch_one(&f.pool)
                .await
                .unwrap();
                sleep(&f, &op, "paused").await;
            }
        }
        ended_once(&f, "outcome-unknown", code, S::Interrupted, case).await;
        drain(&f, now + 40_000).await;
        match case {
            // The computer sleeps: only a person's message wakes it again.
            "forced-sleep" | "forced-sleep-alone" => {
                assert_eq!(wakes(&f).await - resumes, i64::from(waiting), "{case}");
            }
            "archived" => {}
            _ => {
                let next = stored(&f, "waits").await;
                assert_eq!(
                    (&next["state"], &next["claimed_command_id"]),
                    (&json!("claimed"), &json!("waits:1")),
                    "{case}: what waited is sent"
                );
            }
        }
        // Nor later, however often the queue is looked at.
        for tick in 1..4 {
            drain(&f, now + 40_000 + 400_000 * tick).await;
        }
        ended_once(&f, "outcome-unknown", code, S::Interrupted, case).await;
        let retry = serde_json::from_value(json!({"verb":"retry"})).unwrap();
        let refused = f
            .control
            .message_act(WS, &access(), CHAT, MESSAGE, &retry, now + 2_000_000)
            .await
            .unwrap_err();
        assert_eq!(refused.code, "cloud_task_message_not_retryable", "{case}");
        f.close().await;
    }
}
