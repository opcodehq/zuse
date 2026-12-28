//! One record per message, on PostgreSQL under the restricted role: one test
//! per writer, what an older server does with this server's rows, and what
//! released apps send and read.
use super::asset_release::{DISK, Fixture, SESSION, WS, access, execute, fixture, run};
use super::*;
use crate::runtime::messages::{Origin, transitions as t};
use zuse_protocol::cloud_task_commands::{self as w, ExecutionState as E, MessageRecord};
use zuse_protocol::messages::SettingsView;

/// A computer whose launch message has ended: its conversation is free.
pub(super) async fn idle() -> Fixture {
    let f = fixture(&[]).await;
    execute(&f.control, &launch(), &[E::Starting, E::Completed], f.now).await;
    paid(&f).await;
    f
}
/// Waking a computer checks the plan first.
pub(super) async fn paid(f: &Fixture) {
    let owner = access().owner_id;
    sqlx::query("INSERT INTO api_entitlements(entitlement_id,account_id,kind,provider,status,paid_through,created_at,updated_at) VALUES('messages-plan',$1,'cloud-workspace','polar','active',$2,$3,$3)")
        .bind(&owner).bind(f.now + 86_400_000).bind(f.now).execute(&f.pool).await.unwrap();
    sqlx::query("INSERT INTO api_cloud_billing_periods(period_id,account_id,status,period_start,period_end,base_price_micros,included_provider_cost_micros,markup_basis_points,price_catalog_version,overage_cap_micros,created_at,updated_at) VALUES('messages-period',$1,'manual',$2,$3,0,5000000,0,'fixture',0,$2,$2)")
        .bind(&owner).bind(f.now - 1000).bind(f.now + 86_400_000).execute(&f.pool).await.unwrap();
}
pub(super) fn launch() -> String {
    format!("launch:{WS}")
}
pub(super) fn queue(id: &str, text: &str) -> w::Request {
    w::Request {
        command_id: format!("c:{id}"),
        session_id: SESSION.into(),
        wake: w::WakePolicy::PreserveSleep,
        action: w::Action::Queue {
            queue_id: id.into(),
            message_id: id.into(),
            input: w::Input::text(text.into()),
            hold_for_turn_end: true,
            join_turn: false,
        },
    }
}
pub(super) async fn send(f: &Fixture, request: w::Request, now: i64) -> Result<Value, ApiError> {
    f.control
        .task_command_submit(WS, &access(), request, now)
        .await
}
pub(super) async fn drain(f: &Fixture, now: i64) {
    f.control.work_task_drain_for(WS, now).await.unwrap();
}
pub(super) async fn history(f: &Fixture) -> Value {
    f.control
        .task_history(&access(), WS, SESSION, None)
        .await
        .unwrap()
}
pub(super) async fn record(f: &Fixture, message: &str) -> MessageRecord {
    let page = history(f).await;
    let records: Vec<MessageRecord> = serde_json::from_value(page["messages"].clone()).unwrap();
    let mut found = records.into_iter().filter(|r| r.message_id == message);
    let one = found.next().expect("the message has a record");
    assert!(found.next().is_none(), "one message, one record");
    one
}
pub(super) async fn shown(f: &Fixture, message: &str) -> (w::MessageState, Option<String>) {
    let record = record(f, message).await;
    (record.state, record.held_reason)
}
pub(super) async fn admission(f: &Fixture, message: &str) -> Value {
    history(f).await["commandAdmissions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["messageId"] == message)
        .cloned()
        .unwrap_or(Value::Null)
}
pub(super) async fn stored(f: &Fixture, message: &str) -> Value {
    sqlx::query_scalar("SELECT to_jsonb(q) FROM zuse_rust_task_command_queue q WHERE workspace_id=$1 AND message_id=$2")
        .bind(WS).bind(message).fetch_one(&f.application).await.unwrap()
}
pub(super) async fn attempt(f: &Fixture, command: &str) -> Value {
    sqlx::query_scalar("SELECT to_jsonb(e) FROM zuse_rust_task_command_execution e WHERE workspace_id=$1 AND command_id=$2")
        .bind(WS).bind(command).fetch_optional(&f.application).await.unwrap().unwrap_or(Value::Null)
}
pub(super) async fn count(f: &Fixture, sql: &str) -> i64 {
    sqlx::query_scalar(sql)
        .bind(WS)
        .fetch_one(&f.application)
        .await
        .unwrap()
}
pub(super) async fn queue_events(f: &Fixture) -> i64 {
    count(f, "SELECT count(*) FROM zuse_rust_account_event_outbox WHERE workspace_id=$1 AND kind='task-command-queue'").await
}
/// The computer asleep. Its last pause is `phase`: `paused` can wake,
/// `quiesced` cannot yet.
pub(super) async fn sleep(f: &Fixture, op: &str, phase: &str) {
    sqlx::query("INSERT INTO zuse_rust_lifecycle_operations(operation_id,workspace_id,command_id,generation,source_machine_id,storage_incarnation_id,action,phase,created_at,updated_at) VALUES($1,$2,$1,1,'release-machine',$3,'pause',$4,$5,$5) ON CONFLICT(operation_id) DO UPDATE SET phase=EXCLUDED.phase")
        .bind(op).bind(WS).bind(DISK).bind(phase).bind(f.now).execute(&f.pool).await.unwrap();
    sqlx::query("UPDATE api_cloud_workspaces SET state='paused',desired_state='paused',runtime_state='offline',request_config=jsonb_set(request_config||$2,'{rustStorageEnrollment,capabilities}',request_config#>'{rustStorageEnrollment,capabilities}'||$3) WHERE workspace_id=$1")
        .bind(WS).bind(json!({"rustLifecycleOperation":{"id":op,"action":"pause","phase":phase}}))
        .bind(json!([zuse_protocol::cloud_lifecycle::CAPABILITY])).execute(&f.pool).await.unwrap();
}
pub(super) async fn awake(f: &Fixture) {
    sqlx::query("UPDATE api_cloud_workspaces SET state='ready',desired_state='ready',runtime_state='online' WHERE workspace_id=$1")
        .bind(WS).execute(&f.pool).await.unwrap();
}
async fn wakes(f: &Fixture) -> i64 {
    count(f, "SELECT count(*) FROM zuse_rust_lifecycle_operations WHERE workspace_id=$1 AND action='resume'").await
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_message_waits_behind_a_turn_then_runs_as_its_first_attempt() {
    let f = fixture(&[]).await;
    let now = f.now;
    // Only the launch message is there, with a record from its creation.
    assert_eq!(
        shown(&f, &format!("turn:{WS}")).await.0,
        w::MessageState::Accepted
    );
    send(&f, queue("m1", "Next"), now).await.unwrap();
    drain(&f, now).await;
    assert_eq!(
        shown(&f, "m1").await,
        (w::MessageState::Held, Some("turn-running".into()))
    );
    assert_eq!(record(&f, "m1").await.position, Some(1));
    send(&f, queue("m2", "After that"), now).await.unwrap();
    assert_eq!(shown(&f, "m2").await.1.as_deref(), Some("earlier-message"));

    execute(&f.control, &launch(), &[E::Starting, E::Completed], now).await;
    drain(&f, now + 40_000).await;
    let row = stored(&f, "m1").await;
    assert_eq!(row["state"], "claimed");
    assert_eq!(row["claimed_command_id"], "m1:1");
    assert_eq!(row["origin"], "app");
    assert_eq!(shown(&f, "m1").await, (w::MessageState::Accepted, None));

    execute(&f.control, "m1:1", &[], now + 40_001).await;
    let delivered = record(&f, "m1").await;
    assert_eq!(delivered.state, w::MessageState::Delivered);
    assert_eq!(delivered.delivered_at, Some(now + 40_001));
    assert_eq!((delivered.started_at, delivered.finished_at), (None, None));
    assert_eq!(delivered.input.text, "Next");
    assert_eq!(delivered.attempt, 1);
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_message_sent_at_once_has_a_record_and_the_same_one_again_is_not_a_second() {
    let f = idle().await;
    let events = queue_events(&f).await;
    let sent = run("run:one", &[]);
    let accepted = send(&f, sent.clone(), f.now).await.unwrap();
    assert!(accepted["waitingFor"].is_null() && accepted["queuedItemId"].is_null());
    let row = stored(&f, "m:run:one").await;
    assert_eq!(row["state"], "claimed");
    assert_eq!(row["claimed_command_id"], "run:one");
    assert_eq!(
        queue_events(&f).await,
        events,
        "it never waited in the queue"
    );
    assert_eq!(
        shown(&f, "m:run:one").await,
        (w::MessageState::Accepted, None)
    );

    // Its reply was lost and the app sends it again under a new command.
    let mut again = sent.clone();
    again.command_id = "run:one-again".into();
    let known = send(&f, again, f.now + 1).await.unwrap();
    assert_eq!(known["durablyAdmitted"], true);
    assert_eq!(known["executionCommandId"], "run:one");
    assert_eq!(attempt(&f, "run:one-again").await, Value::Null);

    // The same id is the same message, whatever a repeat says.
    let mut other = sent;
    other.command_id = "run:other".into();
    if let w::Action::Submit {
        payload: zuse_protocol::session_commands::SessionCommandPayload::Run { request, .. },
        ..
    } = &mut other.action
    {
        request.prompt = "Something else".into();
    }
    let known = send(&f, other, f.now + 2).await.unwrap();
    assert_eq!(known["executionCommandId"], "run:one");
    assert_eq!(attempt(&f, "run:other").await, Value::Null);

    execute(
        &f.control,
        "run:one",
        &[E::Starting, E::Running, E::Completed],
        f.now + 5,
    )
    .await;
    let done = record(&f, "m:run:one").await;
    assert_eq!(done.state, w::MessageState::Finished);
    assert_eq!(
        (done.delivered_at, done.started_at, done.finished_at),
        (Some(f.now + 5), Some(f.now + 5), Some(f.now + 5))
    );
    f.close().await;
}

/// A person stopped a turn, which pauses the queue, and the computer fell
/// asleep. The message they send next is what resumes the queue: it starts
/// the computer too, and is never sealed for one that stays asleep.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_message_sent_after_a_stop_wakes_its_sleeping_computer() {
    let f = idle().await;
    sqlx::query(
        "UPDATE zuse_rust_task_command_sessions SET queue_paused=true WHERE workspace_id=$1",
    )
    .bind(WS)
    .execute(&f.pool)
    .await
    .unwrap();
    sleep(&f, "pause", "paused").await;
    let mut request = run("run:after-stop", &[]);
    request.wake = w::WakePolicy::ExplicitResume;
    let accepted = send(&f, request, f.now).await.unwrap();
    assert_eq!(wakes(&f).await, 1, "{accepted}");
    assert_eq!(accepted["wake"]["state"], "waking");
    assert_eq!(count(&f, "SELECT count(*) FROM zuse_rust_task_command_sessions WHERE workspace_id=$1 AND queue_paused").await, 0);
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_message_whose_wake_fails_waits_and_wakes_the_computer_once_it_can() {
    let f = idle().await;
    sleep(&f, "pause", "quiesced").await;
    let mut request = run("run:asleep", &[]);
    request.wake = w::WakePolicy::ExplicitResume;
    let accepted = send(&f, request, f.now).await.unwrap();
    // Nothing of the failed send is left but the waiting message, worded for
    // released apps as the reason they know.
    assert_eq!(accepted["durablyAdmitted"], true);
    assert_eq!(accepted["waitingFor"], w::QUEUE_COMPUTER_ASLEEP);
    assert_eq!(accepted["queuedItemId"], "m:run:asleep");
    assert_eq!(attempt(&f, "run:asleep").await, Value::Null);
    let asleep = (w::MessageState::Held, Some("computer-asleep".into()));
    assert_eq!(shown(&f, "m:run:asleep").await, asleep);
    drain(&f, f.now + 31_000).await;
    assert_eq!(wakes(&f).await, 0);
    assert_eq!(shown(&f, "m:run:asleep").await, asleep, "still said so");

    // The computer can wake now: the message asks again when its next wake
    // is due, five minutes after the second.
    sleep(&f, "pause", "paused").await;
    drain(&f, f.now + 62_000).await;
    assert_eq!(wakes(&f).await, 0);
    drain(&f, f.now + 332_000).await;
    assert_eq!(wakes(&f).await, 1);
    // It fell asleep again before taking it: not woken over and over.
    sqlx::query("UPDATE zuse_rust_lifecycle_operations SET phase='ready' WHERE action='resume'")
        .execute(&f.pool)
        .await
        .unwrap();
    sleep(&f, "pause-again", "paused").await;
    for tick in 2..5 {
        drain(&f, f.now + 332_000 * tick).await;
    }
    assert_eq!(wakes(&f).await, 1, "three wakes for a message");
    assert_eq!(
        shown(&f, "m:run:asleep").await.1.as_deref(),
        Some("computer-needs-attention")
    );
    awake(&f).await;
    drain(&f, f.now + 2_000_000).await;
    assert_eq!(attempt(&f, "m:run:asleep:1").await["state"], "queued");
    assert_eq!(
        count(&f, "SELECT count(*) FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND message_id='m:run:asleep'").await,
        1
    );
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_queued_message_wakes_a_sleeping_computer_once_whoever_sent_it() {
    let f = idle().await;
    sleep(&f, "pause", "paused").await;
    // An agent on another computer may not wake this one by writing to it.
    f.control
        .task_command_submit_with(
            WS,
            &access(),
            queue("from-agent", "Hello"),
            Origin::Thread,
            f.now,
        )
        .await
        .unwrap();
    assert_eq!(wakes(&f).await, 0);
    // The desktop queues without asking for a wake; a person still gets one.
    let accepted = send(&f, queue("m1", "Later"), f.now).await.unwrap();
    assert_eq!(accepted["wake"]["state"], "waking");
    assert_eq!(wakes(&f).await, 1);
    // Sent again, and another behind it: the computer is already waking.
    assert_eq!(
        send(&f, queue("m1", "Later"), f.now + 1).await.unwrap(),
        accepted
    );
    send(&f, queue("m2", "And this"), f.now + 2).await.unwrap();
    assert_eq!(wakes(&f).await, 1);
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn an_interrupted_message_never_blocks_its_conversation() {
    let f = idle().await;
    send(&f, run("run:lost", &[]), f.now).await.unwrap();
    execute(&f.control, "run:lost", &[E::Starting, E::Running], f.now).await;
    send(&f, queue("next", "Carry on"), f.now).await.unwrap();
    let mut tx = f.application.begin().await.unwrap();
    let lost = t::lost_tx(
        &mut *tx,
        WS,
        t::Lost::Replaced {
            generation: 2,
            disk: DISK,
        },
        f.now + 1,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(lost, [("run:lost".to_owned(), SESSION.to_owned())]);
    assert_eq!(
        shown(&f, "m:run:lost").await,
        (w::MessageState::Interrupted, None)
    );
    // An older server and its guard read it as reviewed; released apps still
    // offer Retry for it.
    let row = attempt(&f, "run:lost").await;
    assert_eq!(row["unknown_reviewed"], true);
    assert_eq!(admission(&f, "m:run:lost").await["unknownReviewed"], false);

    // What waited behind it goes, and a new message is not refused.
    drain(&f, f.now + 40_000).await;
    assert_eq!(attempt(&f, "next:1").await["state"], "queued");
    send(&f, run("run:new", &[]), f.now + 40_001).await.unwrap();

    // 0.29.3 reviews it when a person dismisses it or sends past it, maybe
    // twice.
    for (n, id) in ["review-1", "review-2"].into_iter().enumerate() {
        let review = w::Request {
            command_id: id.into(),
            session_id: SESSION.into(),
            wake: w::WakePolicy::PreserveSleep,
            action: w::Action::ReviewUnknown {
                interrupted_command_id: "run:lost".into(),
            },
        };
        let reviewed = send(&f, review, f.now + 40_002 + n as i64).await.unwrap();
        assert_eq!(reviewed["reviewed"], true);
        assert_eq!(admission(&f, "m:run:lost").await["unknownReviewed"], true);
    }
    let missing = w::Request {
        command_id: "review-3".into(),
        session_id: SESSION.into(),
        wake: w::WakePolicy::PreserveSleep,
        action: w::Action::ReviewUnknown {
            interrupted_command_id: "never-sent".into(),
        },
    };
    assert_eq!(
        send(&f, missing, f.now + 40_005).await.unwrap_err().code,
        "cloud_task_unknown_outcome_not_found"
    );
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn each_way_an_attempt_ends_without_a_reply_has_its_own_state() {
    let f = idle().await;
    let mut conn = f.application.acquire().await.unwrap();
    let ack = |command: &str, fingerprint: &Value, state, category: Option<&str>| {
        zuse_protocol::cloud_commands::RuntimeAcknowledgment {
            command_id: command.into(),
            lease_token: String::new(),
            fingerprint: fingerprint.as_str().unwrap().into(),
            state,
            category: category.map(str::to_owned),
            result_iv: None,
            result_ciphertext: None,
        }
    };
    use zuse_protocol::cloud_commands::AcknowledgmentState as A;
    // Refused by the computer: failed, with its reason when it is a code.
    send(&f, run("run:refused", &[]), f.now).await.unwrap();
    let fingerprint = attempt(&f, "run:refused").await["fingerprint"].clone();
    // An answer about another version of it changes nothing.
    let stale = ack("run:refused", &json!("stale"), A::Rejected, None);
    t::delivered_tx(&mut conn, WS, &stale, f.now).await.unwrap();
    assert_eq!(attempt(&f, "run:refused").await["state"], "queued");
    let refused = ack("run:refused", &fingerprint, A::Rejected, Some("Free text"));
    t::delivered_tx(&mut conn, WS, &refused, f.now + 1)
        .await
        .unwrap();
    let row = attempt(&f, "run:refused").await;
    assert_eq!(
        (&row["state"], &row["error_code"]),
        (&json!("failed"), &json!("command-admission-rejected"))
    );
    // An ended attempt stays ended.
    let late = ack("run:refused", &fingerprint, A::Expired, None);
    t::delivered_tx(&mut conn, WS, &late, f.now + 2)
        .await
        .unwrap();
    assert_eq!(attempt(&f, "run:refused").await["state"], "failed");

    // Live, then silent for too long: failed, not interrupted.
    send(&f, run("run:stalled", &[]), f.now).await.unwrap();
    let stalled = t::Lost::Stalled {
        command: "run:stalled",
    };
    assert!(
        t::lost_tx(&mut conn, WS, stalled, f.now)
            .await
            .unwrap()
            .is_empty(),
        "one that never started cannot stall"
    );
    execute(&f.control, "run:stalled", &[E::Starting, E::Running], f.now).await;
    let stalled = t::Lost::Stalled {
        command: "run:stalled",
    };
    assert_eq!(
        t::lost_tx(&mut conn, WS, stalled, f.now)
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(shown(&f, "m:run:stalled").await.0, w::MessageState::Failed);

    // The process is gone: only what had started is interrupted.
    send(&f, run("run:gone", &[]), f.now).await.unwrap();
    execute(&f.control, "run:gone", &[E::Starting], f.now).await;
    send(&f, run("run:waiting", &[]), f.now).await.unwrap();
    let gone = t::lost_tx(&mut conn, WS, t::Lost::ProcessGone, f.now)
        .await
        .unwrap();
    assert_eq!(gone, [("run:gone".to_owned(), SESSION.to_owned())]);

    // Removed before any computer had it, on both of its records.
    let mut tx = f.application.begin().await.unwrap();
    for (command, cancelled) in [("run:waiting", 1), ("run:gone", 0), ("run:waiting", 0)] {
        assert_eq!(
            t::cancel_tx(&mut tx, WS, t::Unsent::Removed { command }, f.now)
                .await
                .unwrap()
                .len(),
            cancelled,
            "{command}"
        );
    }
    tx.commit().await.unwrap();
    assert_eq!(
        shown(&f, "m:run:waiting").await.0,
        w::MessageState::Cancelled
    );
    let mailbox: String = sqlx::query_scalar(
        "SELECT state FROM zuse_rust_mailbox_commands WHERE command_id='run:waiting'",
    )
    .fetch_one(&f.application)
    .await
    .unwrap();
    assert_eq!(mailbox, "cancelled");
    drop(conn);
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_retried_message_is_the_same_message_and_its_next_attempt() {
    let f = idle().await;
    let mut conn = f.application.acquire().await.unwrap();
    send(&f, run("run:first", &[]), f.now).await.unwrap();
    assert!(
        !t::retry_tx(&mut conn, WS, SESSION, "m:run:first", f.now)
            .await
            .unwrap(),
        "it has not failed"
    );
    execute(&f.control, "run:first", &[E::Starting, E::Failed], f.now).await;
    assert!(
        t::retry_tx(&mut conn, WS, SESSION, "m:run:first", f.now + 1)
            .await
            .unwrap()
    );
    assert!(
        !t::retry_tx(&mut conn, WS, SESSION, "m:run:first", f.now + 1)
            .await
            .unwrap(),
        "one retry per failure"
    );
    let row = stored(&f, "m:run:first").await;
    assert_eq!(
        (&row["attempt"], &row["state"]),
        (&json!(2), &json!("queued"))
    );
    assert!(row["retry_cause"].is_string());
    let first = attempt(&f, "run:first").await;
    assert_eq!(first["state"], "failed", "the ended attempt keeps its row");
    assert!(first["message_id"].is_null());

    let mut tx = f.application.begin().await.unwrap();
    let workspace: Value =
        sqlx::query_scalar("SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id=$1")
            .bind(WS)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    f.control
        .enqueue_task_drain_tx(&mut tx, &workspace, SESSION, f.now + 1)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    drain(&f, f.now + 2).await;
    assert_eq!(attempt(&f, "m:run:first:2").await["state"], "queued");
    execute(
        &f.control,
        "m:run:first:2",
        &[E::Starting, E::Completed],
        f.now + 3,
    )
    .await;
    let done = record(&f, "m:run:first").await;
    assert_eq!((done.state, done.attempt), (w::MessageState::Finished, 2));
    assert!(
        !t::retry_tx(&mut conn, WS, SESSION, "m:run:first", f.now + 4)
            .await
            .unwrap(),
        "a finished message never runs again"
    );
    drop(conn);
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_waiting_message_can_be_removed_or_moved_with_its_conversation() {
    let f = fixture(&[]).await;
    let mut conn = f.application.acquire().await.unwrap();
    for id in ["removed", "moved", "returned"] {
        send(&f, queue(id, id), f.now).await.unwrap();
    }
    assert!(
        t::remove_tx(&mut conn, WS, SESSION, "removed", f.now + 1)
            .await
            .unwrap()
    );
    assert!(
        !t::remove_tx(&mut conn, WS, SESSION, "removed", f.now + 1)
            .await
            .unwrap()
    );
    let removed = record(&f, "removed").await;
    assert_eq!(removed.state, w::MessageState::Cancelled);
    assert_eq!(removed.finished_at, Some(f.now + 1));
    // Sent again after it was removed: a new decision, one row.
    let again = send(&f, queue("removed", "removed"), f.now + 2).await;
    assert_eq!(
        again.unwrap()["state"],
        "queued",
        "the same command still gets its first answer"
    );
    assert_eq!(stored(&f, "removed").await["state"], "deleted");

    // The fixture has no handoff columns: they come with their own migration.
    drop(conn);
    sqlx::raw_sql(include_str!(
        "../../../../migrations/0069_handoff_carried_queue.sql"
    ))
    .execute(&f.pool)
    .await
    .unwrap();
    let mut conn = f.pool.acquire().await.unwrap();
    t::carry_tx(&mut conn, WS, SESSION, "handoff", f.now + 3)
        .await
        .unwrap();
    assert_eq!(
        shown(&f, "moved").await,
        (
            w::MessageState::Held,
            Some("moving-to-another-computer".into())
        )
    );
    assert_eq!(
        t::carried_back_tx(&mut conn, WS, SESSION, "handoff", f.now + 4)
            .await
            .unwrap(),
        2
    );
    assert_eq!(stored(&f, "moved").await["state"], "queued");
    t::carry_tx(&mut conn, WS, SESSION, "handoff", f.now + 5)
        .await
        .unwrap();
    let mut away = t::carried_away_tx(&mut conn, WS, SESSION, "handoff", f.now + 6)
        .await
        .unwrap();
    away.sort();
    assert_eq!(away, ["moved", "returned"]);
    drop(conn);
    let page = history(&f).await;
    let left: Vec<&str> = page["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|m| m["messageId"].as_str())
        .collect();
    assert!(
        !left.contains(&"moved"),
        "the other computer has it: {left:?}"
    );
    f.close().await;
}

/// The statements the server before this one (0.29.3) runs on these tables,
/// word for word. A rollback puts it in front of rows this server wrote.
mod previous {
    pub const HEAD: &str = "SELECT to_jsonb(q) FROM zuse_rust_task_command_queue q WHERE workspace_id=$1 AND session_id=$2 AND state='queued' ORDER BY position,queue_id LIMIT 1 FOR UPDATE";
    pub const BUSY: &str = "SELECT EXISTS(SELECT 1 FROM zuse_rust_task_command_execution e JOIN zuse_rust_mailbox_commands c USING(workspace_id,command_id) WHERE e.workspace_id=$1 AND e.session_id=$2 AND (c.lane LIKE 'task-execution:%' OR (c.lane='task-control:'||e.session_id AND c.envelope->>'kind'='zuse.session.steer' AND e.message_id IS NOT NULL AND e.state IN ('starting','running','waiting-input','outcome-unknown'))) AND (e.state IN ('queued','starting','running','waiting-input') OR (e.state='outcome-unknown' AND NOT e.unknown_reviewed)))";
    pub const REVIEW: &str = "SELECT EXISTS(SELECT 1 FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND session_id=$2 AND state='outcome-unknown' AND NOT unknown_reviewed)";
    pub const EXECUTION: &str = "INSERT INTO zuse_rust_task_command_execution(workspace_id,command_id,session_id,message_id,fingerprint,state,presentation_ciphertext,created_at,updated_at) VALUES($1,$2,$3,$4,$5,'queued',$6,$7,$7)";
    pub const CLAIM: &str = "UPDATE zuse_rust_task_command_queue SET state='claimed',claimed_command_id=$4,updated_at=$5 WHERE workspace_id=$1 AND session_id=$2 AND queue_id=$3 AND state='queued'";
    pub const QUEUE: &str = "INSERT INTO zuse_rust_task_command_queue(workspace_id,session_id,queue_id,message_id,actor_id,actor,revision,position,state,hold_for_turn_end,ciphertext,created_at,updated_at) VALUES($1,$2,$3,$4,$5,$6,1,$7,'queued',$8,$9,$10,$10) ON CONFLICT DO NOTHING";
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_rolled_back_server_loses_no_message_and_a_new_one_reads_what_it_left() {
    let f = idle().await;
    // This server interrupted one message and holds another.
    send(&f, run("run:lost", &[]), f.now).await.unwrap();
    execute(&f.control, "run:lost", &[E::Starting], f.now).await;
    let mut conn = f.application.acquire().await.unwrap();
    t::lost_tx(&mut conn, WS, t::Lost::ProcessGone, f.now)
        .await
        .unwrap();
    sleep(&f, "pause", "quiesced").await;
    let mut held = run("run:held", &[]);
    held.wake = w::WakePolicy::ExplicitResume;
    send(&f, held, f.now).await.unwrap();

    // The previous server: nothing to review, nothing running, and the held
    // message is next in its queue with text it can open.
    awake(&f).await;
    for (sql, what) in [
        (previous::BUSY, "nothing holds the queue"),
        (previous::REVIEW, "nothing waits for review"),
    ] {
        let blocked: bool = sqlx::query_scalar(sql)
            .bind(WS)
            .bind(SESSION)
            .fetch_one(&mut *conn)
            .await
            .unwrap();
        assert!(!blocked, "{what}");
    }
    let head: Value = sqlx::query_scalar(previous::HEAD)
        .bind(WS)
        .bind(SESSION)
        .fetch_one(&mut *conn)
        .await
        .unwrap();
    assert_eq!(head["message_id"], "m:run:held");
    let workspace = json!({"workspace_id":WS,"account_id":access().owner_id});
    let input = f
        .control
        .open_queue_input(&workspace, SESSION, &head)
        .unwrap();
    assert_eq!(input.text, "read the file");
    // It promotes it with its own statements and its own command id.
    sqlx::query(previous::EXECUTION)
        .bind(WS)
        .bind("queue:digest")
        .bind(SESSION)
        .bind("m:run:held")
        .bind("fingerprint")
        .bind("unread")
        .bind(f.now + 1)
        .execute(&mut *conn)
        .await
        .unwrap();
    let claimed = sqlx::query(previous::CLAIM)
        .bind(WS)
        .bind(SESSION)
        .bind("m:run:held")
        .bind("queue:digest")
        .bind(f.now + 1)
        .execute(&mut *conn)
        .await
        .unwrap();
    assert_eq!(claimed.rows_affected(), 1);
    // And it queues one of its own, without the new columns.
    let ciphertext = f
        .control
        .seal_message(&access(), WS, SESSION, "old", &w::Input::text("Old".into()))
        .unwrap();
    sqlx::query(previous::QUEUE)
        .bind(WS)
        .bind(SESSION)
        .bind("old")
        .bind("old")
        .bind("user-test")
        .bind(None::<Value>)
        .bind(9_i64)
        .bind(false)
        .bind(ciphertext)
        .bind(f.now + 2)
        .execute(&mut *conn)
        .await
        .unwrap();
    drop(conn);

    // This server again: every message is there once, whoever sent it on.
    sqlx::query("DELETE FROM zuse_rust_task_command_execution WHERE command_id='queue:digest'")
        .execute(&f.pool)
        .await
        .unwrap();
    assert_eq!(
        shown(&f, "m:run:held").await,
        (w::MessageState::Accepted, None),
        "claimed, its attempt not known"
    );
    assert_eq!(shown(&f, "old").await, (w::MessageState::Accepted, None));
    assert_eq!(record(&f, "old").await.attempt, 1);
    f.close().await;
}

#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_message_from_before_records_is_read_from_its_attempt() {
    let f = idle().await;
    send(&f, run("run:before", &[]), f.now).await.unwrap();
    // What the previous server left: an execution row and no message row.
    sqlx::query("DELETE FROM zuse_rust_task_command_queue WHERE message_id='m:run:before'")
        .execute(&f.pool)
        .await
        .unwrap();
    let old = record(&f, "m:run:before").await;
    assert_eq!(old.state, w::MessageState::Accepted);
    assert_eq!(old.input.text, "read the file");
    // A row nobody can open is left out; the rest of the history is not.
    sqlx::query(
        "UPDATE zuse_rust_task_command_queue SET ciphertext='unreadable' WHERE message_id=$1",
    )
    .bind(format!("turn:{WS}"))
    .execute(&f.pool)
    .await
    .unwrap();
    let page = history(&f).await;
    assert_eq!(page["messages"].as_array().unwrap().len(), 1);
    f.close().await;
}

/// Requests as released apps write them, byte for byte in shape: no `plan`,
/// no `origin`, no new field.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn released_apps_send_and_read_what_they_always_did() {
    let f = idle().await;
    let selection = json!({"harness":"codex","model":"fixture","reasoning":null,"modelOptions":{},"sandbox":"workspace-write"});
    // A plain cloud chat, and an Intern's direct run.
    let direct = json!({"commandId":"desktop-run","sessionId":SESSION,"wake":"explicit-resume","action":{"type":"submit","messageId":"desktop-message","attachments":[],"payload":{"kind":"run","messageId":"desktop-message","request":{"prompt":"Hi","harness":"codex","model":"fixture","cwd":".","sandbox":"workspace-write"}}}});
    // The desktop's and the web app's queue: no wake. A phone's: a wake.
    let queued = |id: &str, wake: Option<&str>| {
        let mut request = json!({"commandId":format!("c-{id}"),"sessionId":SESSION,"action":{"type":"queue","queueId":id,"messageId":id,"holdForTurnEnd":true,"input":{"text":"Later","runSelection":selection}}});
        if let Some(wake) = wake {
            request["wake"] = json!(wake);
        }
        request
    };
    let post = async |request: Value| {
        send(&f, serde_json::from_value(request).unwrap(), f.now)
            .await
            .unwrap()
    };
    let sent = post(direct).await;
    assert_eq!(sent["commandId"], "desktop-run");
    assert_eq!(sent["durablyAdmitted"], true);
    for key in ["workspaceSequence", "acceptedAt", "state"] {
        assert!(!sent[key].is_null(), "0.29.3 reads {key}: {sent}");
    }
    assert!(sent["waitingFor"].is_null(), "it was not queued");
    for (id, wake) in [("desktop", None), ("phone", Some("explicit-resume"))] {
        let answer = post(queued(id, wake)).await;
        assert_eq!(answer["id"], id);
        assert_eq!(answer["revision"], 1);
        assert_eq!(answer["state"], "queued");
    }
    // The queue page and the admissions they render are what they were: the
    // new record is beside them, never instead.
    let page = f
        .control
        .task_command_queue(WS, &access(), SESSION)
        .await
        .unwrap();
    let ids: Vec<&str> = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|item| item["id"].as_str())
        .collect();
    assert_eq!(
        ids,
        ["desktop", "phone"],
        "one sent at once never shows here"
    );
    let row = admission(&f, "desktop-message").await;
    assert_eq!(row["commandId"], "desktop-run");
    assert_eq!(row["executionState"], "queued");
    assert_eq!(row["unknownReviewed"], false);
    assert_eq!(row["text"], "Hi");
    // Editing, removing and sending a waiting message use its first revision.
    post(json!({"commandId":"edit","sessionId":SESSION,"action":{"type":"edit","queueId":"desktop","revision":1,"input":{"text":"Edited","runSelection":selection}}})).await;
    post(json!({"commandId":"delete","sessionId":SESSION,"action":{"type":"delete","queueId":"phone","revision":1}})).await;
    let now = post(json!({"commandId":"send-now","sessionId":SESSION,"action":{"type":"send-now","queueId":"desktop","revision":2}})).await;
    assert_eq!(now["messageId"], "desktop");
    assert_eq!(record(&f, "desktop").await.input.text, "Edited");
    assert_eq!(
        stored(&f, "desktop").await["claimed_command_id"],
        "send-now"
    );
    f.close().await;
}

/// A message id is one message of its conversation, whoever sends it again:
/// the repeat is answered with where that message is and changes nothing.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn sending_again_never_makes_a_second_message() {
    let f = idle().await;
    send(&f, queue("mine", "Mine"), f.now).await.unwrap();
    let rows = "SELECT count(*) FROM zuse_rust_task_command_queue WHERE workspace_id=$1";
    let before = count(&f, rows).await;
    sqlx::query(
        "UPDATE zuse_rust_task_command_queue SET actor_id='someone-else' WHERE message_id='mine'",
    )
    .execute(&f.pool)
    .await
    .unwrap();
    let mut again = queue("mine", "Mine");
    again.command_id = "again".into();
    let known = send(&f, again, f.now + 1).await.unwrap();
    assert_eq!(known["messageId"], "mine");
    assert_eq!(count(&f, rows).await, before);
    assert_eq!(stored(&f, "mine").await["actor_id"], "someone-else");
    f.close().await;
}

/// The computer started again on the same disk, with a runtime that reads the
/// message lifecycle or (`lifecycle` false) one from before it.
pub(super) async fn restarted(f: &Fixture, generation: i64, lifecycle: bool) {
    sqlx::query("UPDATE zuse_rust_control_owners SET generation=$2 WHERE resource_kind='workspace' AND resource_id=$1")
        .bind(WS).bind(generation).execute(&f.pool).await.unwrap();
    let capabilities = if lifecycle {
        json!([w::MESSAGE_LIFECYCLE_CAPABILITY])
    } else {
        json!([])
    };
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config||$2,'{rustStorageEnrollment,generation}',$3) WHERE workspace_id=$1")
        .bind(WS)
        .bind(json!({"runtimeGeneration":generation,"gatewayEpoch":generation,"messageRedeliveryGeneration":generation,"runtimeBootstrapReceipt":{"workspaceId":WS,"generation":generation,"gatewayEpoch":generation,"capabilities":capabilities}}))
        .bind(json!(generation)).execute(&f.pool).await.unwrap();
}
pub(super) async fn lease(
    f: &Fixture,
    now: i64,
) -> Vec<zuse_protocol::cloud_commands::RuntimeLease> {
    asked(f, now).await.unwrap()
}
/// The computer asks for what waits for it; the server may refuse.
pub(super) async fn asked(
    f: &Fixture,
    now: i64,
) -> Result<Vec<zuse_protocol::cloud_commands::RuntimeLease>, ApiError> {
    let request = zuse_protocol::cloud_commands::LeaseRequest {
        complete_swap_token: None,
        control_only: false,
        max_items: None,
        storage_incarnation_id: DISK.into(),
        wait_ms: Some(0),
        after_revision: None,
        settings_after: None,
    };
    Ok(f.control
        .command_lease(WS, "runtime-fixture", &request, now)
        .await?
        .leases)
}
pub(super) async fn progress(
    f: &Fixture,
    command: &str,
    revision: i64,
    state: E,
    code: Option<&str>,
    now: i64,
) -> Result<Value, ApiError> {
    says(f, command, revision, state, code, None, now).await
}
/// A report from a runtime that says whether the attempt has acted
/// (`None`: one from before it said).
pub(super) async fn says(
    f: &Fixture,
    command: &str,
    revision: i64,
    state: E,
    code: Option<&str>,
    acted: Option<bool>,
    now: i64,
) -> Result<Value, ApiError> {
    let fingerprint = attempt(f, command).await["fingerprint"]
        .as_str()
        .unwrap()
        .to_owned();
    let report = w::Progress {
        command_id: command.into(),
        fingerprint,
        storage_incarnation_id: DISK.into(),
        revision,
        state,
        turn_id: None,
        error_code: code.map(str::to_owned),
        acted,
    };
    f.control
        .task_command_progress(WS, "runtime-fixture", &report, now)
        .await
}
/// A report that names the turn, as a computer's do from the first output on.
pub(super) async fn in_turn(
    f: &Fixture,
    command: &str,
    revision: i64,
    state: E,
    turn: &str,
    now: i64,
) {
    let report = w::Progress {
        command_id: command.into(),
        fingerprint: attempt(f, command).await["fingerprint"]
            .as_str()
            .unwrap()
            .into(),
        storage_incarnation_id: DISK.into(),
        revision,
        state,
        turn_id: Some(turn.into()),
        error_code: (state == E::Cancelled).then(|| "turn-interrupted".into()),
        acted: Some(true),
    };
    f.control
        .task_command_progress(WS, "runtime-fixture", &report, now)
        .await
        .unwrap();
}
/// Leased and taken by its computer, which has not started its turn.
pub(super) async fn starts(f: &Fixture, command: &str, now: i64) {
    execute(&f.control, command, &[], now).await;
    says(f, command, 1, E::Starting, None, Some(false), now)
        .await
        .unwrap();
}
/// Leased and running, and its computer says it has done nothing yet.
async fn runs_idle(f: &Fixture, command: &str, now: i64) {
    execute(&f.control, command, &[], now).await;
    for (revision, state) in [(1, E::Starting), (2, E::Running)] {
        says(f, command, revision, state, None, Some(false), now)
            .await
            .unwrap();
    }
}
/// The conversation's waiting messages, in the order they will be sent.
async fn waiting(f: &Fixture) -> Vec<String> {
    sqlx::query_scalar("SELECT message_id FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND session_id=$2 AND state='queued' ORDER BY position,queue_id")
        .bind(WS).bind(SESSION).fetch_all(&f.application).await.unwrap()
}
async fn dismiss(f: &Fixture, command: &str, message: &str, now: i64) {
    let dismiss = w::Request {
        command_id: command.into(),
        session_id: SESSION.into(),
        wake: w::WakePolicy::PreserveSleep,
        action: w::Action::Dismiss {
            message_id: message.into(),
        },
    };
    send(f, dismiss, now).await.unwrap();
}
fn retry(command: &str, message: &str) -> w::Request {
    w::Request {
        command_id: command.into(),
        session_id: SESSION.into(),
        wake: w::WakePolicy::ExplicitResume,
        action: w::Action::Retry {
            message_id: message.into(),
        },
    }
}
/// What the computer decrypts of a sealed command.
pub(super) async fn sealed(f: &Fixture, command: &str) -> Value {
    let (envelope, workspace): (Value, Value) = sqlx::query_as("SELECT c.envelope,to_jsonb(w) FROM zuse_rust_mailbox_commands c JOIN api_cloud_workspaces w USING(workspace_id) WHERE workspace_id=$1 AND command_id=$2")
        .bind(WS).bind(command).fetch_one(&f.application).await.unwrap();
    let key = f
        .control
        .master
        .open_transcript_key(
            workspace["account_id"].as_str().unwrap(),
            WS,
            workspace["wrapped_transcript_key"].as_str().unwrap(),
        )
        .unwrap();
    let key = zuse_cloud_runtime::mailbox::CommandKey::parse(&key).unwrap();
    let envelope = serde_json::from_value(envelope).unwrap();
    serde_json::from_slice(&key.decrypt(&envelope).unwrap()).unwrap()
}

/// MSG-30: two messages in one turn. A third one joins it, a person's Stop
/// finds it, and each message ends as the turn ends: none runs again and none
/// is offered to be sent again.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_message_another_one_joined_ends_with_their_turn() {
    for stopped in [false, true] {
        let f = idle().await;
        restarted(&f, 1, true).await;
        let now = f.now;
        let join = |id: &str| {
            let mut join = queue(id, "Also this");
            if let w::Action::Queue {
                join_turn,
                hold_for_turn_end,
                ..
            } = &mut join.action
            {
                *join_turn = true;
                *hold_for_turn_end = false;
            }
            join
        };
        send(&f, run("run:first", &[]), now).await.unwrap();
        execute(&f.control, "run:first", &[E::Starting], now).await;
        in_turn(&f, "run:first", 2, E::Running, "reply-1", now).await;
        send(&f, join("second"), now + 1).await.unwrap();
        let second = stored(&f, "second").await["claimed_command_id"]
            .as_str()
            .unwrap()
            .to_owned();
        execute(&f.control, &second, &[E::Starting], now + 1).await;
        // They are one turn, at the reply it writes now.
        in_turn(&f, "run:first", 3, E::Running, "reply-2", now + 1).await;
        in_turn(&f, &second, 2, E::Running, "reply-2", now + 1).await;
        for message in ["m:run:first", "second"] {
            assert_eq!(shown(&f, message).await.0, w::MessageState::Started);
        }
        send(&f, join("third"), now + 2).await.unwrap();
        let third = stored(&f, "third").await["claimed_command_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let joins = sealed(&f, &third).await;
        assert_eq!(joins["payload"]["kind"], "steer");
        assert_eq!(joins["basedOn"]["turnId"], "reply-2");

        let ends = if stopped {
            let stop = json!({
                "commandId": "stop", "sessionId": SESSION,
                "action": {"type": "submit", "messageId": "m:stop",
                    "payload": {"kind": "interrupt"}, "basedOn": {"turnId": "reply-2"}},
            });
            send(&f, serde_json::from_value(stop).unwrap(), now + 3)
                .await
                .unwrap();
            let bound = sealed(&f, "stop").await["runtimeBinding"]["interruptMessageId"].clone();
            assert!(
                bound == "m:run:first" || bound == "second",
                "the Stop names a message of the turn: {bound}"
            );
            E::Cancelled
        } else {
            execute(&f.control, &third, &[E::Starting], now + 2).await;
            in_turn(&f, &third, 2, E::Running, "reply-3", now + 2).await;
            in_turn(&f, &third, 3, E::Completed, "reply-3", now + 3).await;
            E::Completed
        };
        in_turn(&f, "run:first", 4, ends, "reply-3", now + 4).await;
        in_turn(&f, &second, 3, ends, "reply-3", now + 4).await;
        for message in ["m:run:first", "second"] {
            let record = record(&f, message).await;
            let state = if stopped {
                w::MessageState::Cancelled
            } else {
                w::MessageState::Finished
            };
            assert_eq!((record.state, record.attempt), (state, 1), "{message}");
            assert!(!record.notice_open, "{message}");
            assert_eq!(record.turn_id.as_deref(), Some("reply-3"));
        }
        // No computer had the third yet: the Stop took it back.
        let left: &[&str] = if stopped { &["third"] } else { &[] };
        assert_eq!(waiting(&f).await, left);
        f.close().await;
    }
}

/// MSG-9: a computer that restarts on its disk keeps what it had not started.
/// One it never answered for is handed out again, one it took is its own to
/// settle, and the server ends neither.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_restarted_computer_keeps_the_messages_it_had() {
    let f = idle().await;
    restarted(&f, 1, true).await;
    send(&f, run("run:leased", &[]), f.now).await.unwrap();
    let first = lease(&f, f.now).await;
    assert_eq!(first.len(), 1);

    restarted(&f, 2, true).await;
    let again = lease(&f, f.now + 1).await;
    assert_eq!(again.len(), 1, "handed out again at once");
    assert_eq!(again[0].command.command_id, "run:leased");
    assert_eq!(again[0].runtime_generation, 2);
    assert_ne!(again[0].lease_token, first[0].lease_token);

    // It takes it, reports, and restarts before its agent got it.
    let ack = zuse_protocol::cloud_commands::RuntimeAcknowledgment {
        command_id: "run:leased".into(),
        lease_token: again[0].lease_token.clone(),
        fingerprint: again[0].command.fingerprint.clone(),
        state: zuse_protocol::cloud_commands::AcknowledgmentState::Applied,
        category: None,
        result_iv: None,
        result_ciphertext: None,
    };
    f.control
        .command_ack(WS, "runtime-fixture", &ack, f.now + 1)
        .await
        .unwrap();
    let not_yet = Some(false);
    says(&f, "run:leased", 1, E::Starting, None, not_yet, f.now + 1)
        .await
        .unwrap();
    restarted(&f, 3, true).await;
    // The report it repeats, never having heard the answer, is the same one.
    says(&f, "run:leased", 1, E::Starting, None, not_yet, f.now + 2)
        .await
        .unwrap();
    assert!(lease(&f, f.now + 2).await.is_empty());
    assert_eq!(
        shown(&f, "m:run:leased").await.0,
        w::MessageState::Delivered
    );
    progress(&f, "run:leased", 2, E::Running, None, f.now + 3)
        .await
        .unwrap();
    progress(&f, "run:leased", 3, E::Completed, None, f.now + 4)
        .await
        .unwrap();
    let done = record(&f, "m:run:leased").await;
    assert_eq!((done.state, done.attempt), (w::MessageState::Finished, 1));
    // (A turn whose start was taken does not outlive its process:
    // `a_runtime_that_restarts_after_its_start_was_taken_does_not_run_the_turn`.)

    // An older runtime after a rollback gave up what it had leased: that
    // attempt ends, and the message waits again: today's runtime took it and
    // had not started its agent.
    send(&f, run("run:old", &[]), f.now + 6).await.unwrap();
    assert_eq!(lease(&f, f.now + 6).await.len(), 1);
    restarted(&f, 5, false).await;
    assert!(lease(&f, f.now + 7).await.is_empty());
    assert_eq!(attempt(&f, "run:old").await["state"], "outcome-unknown");
    let old = record(&f, "m:run:old").await;
    assert_eq!((old.state, old.attempt), (w::MessageState::Accepted, 2));
    f.close().await;
}

/// A computer killed with a command it took and never answered for starts
/// again, keeps the command and says that it starts it before it asks for
/// more. Its lease is still answered: the command is handed to it once more
/// for its answer, and what is sent next reaches it.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_restarted_computer_that_reports_a_kept_command_first_still_gets_its_lease() {
    let f = idle().await;
    restarted(&f, 1, true).await;
    send(&f, run("run:kept", &[]), f.now).await.unwrap();
    let first = lease(&f, f.now).await;
    assert_eq!(first.len(), 1);

    restarted(&f, 2, true).await;
    progress(&f, "run:kept", 1, E::Starting, None, f.now + 1)
        .await
        .unwrap();
    let again = asked(&f, f.now + 2)
        .await
        .expect("the lease is answered after the computer reported the command it kept");
    assert_eq!(again.len(), 1, "handed to the computer that keeps it");
    assert_eq!(again[0].command.command_id, "run:kept");
    assert_eq!(again[0].runtime_generation, 2);
    assert_ne!(again[0].lease_token, first[0].lease_token);
    assert_eq!(attempt(&f, "run:kept").await["state"], "starting");
    let ack = zuse_protocol::cloud_commands::RuntimeAcknowledgment {
        command_id: "run:kept".into(),
        lease_token: again[0].lease_token.clone(),
        fingerprint: again[0].command.fingerprint.clone(),
        state: zuse_protocol::cloud_commands::AcknowledgmentState::Applied,
        category: None,
        result_iv: None,
        result_ciphertext: None,
    };
    f.control
        .command_ack(WS, "runtime-fixture", &ack, f.now + 2)
        .await
        .unwrap();
    // Answered for, it is not handed out a third time.
    assert!(asked(&f, f.now + 2).await.unwrap().is_empty());
    progress(&f, "run:kept", 2, E::Running, None, f.now + 3)
        .await
        .unwrap();
    progress(&f, "run:kept", 3, E::Completed, None, f.now + 4)
        .await
        .unwrap();
    let done = record(&f, "m:run:kept").await;
    assert_eq!((done.state, done.attempt), (w::MessageState::Finished, 1));

    // The same, and the kept command is over before the computer asks: it
    // is not handed out again, and the next message is.
    send(&f, run("run:ended", &[]), f.now + 5).await.unwrap();
    assert_eq!(lease(&f, f.now + 5).await.len(), 1);
    restarted(&f, 3, true).await;
    for (revision, state) in [(1, E::Starting), (2, E::Running), (3, E::Completed)] {
        progress(&f, "run:ended", revision, state, None, f.now + 6)
            .await
            .unwrap();
    }
    assert!(asked(&f, f.now + 7).await.unwrap().is_empty());
    send(&f, run("run:next", &[]), f.now + 8).await.unwrap();
    let next = asked(&f, f.now + 8).await.unwrap();
    assert_eq!(next.len(), 1, "the next message reaches the computer");
    assert_eq!(next[0].command.command_id, "run:next");

    // A runtime from before computers kept their messages: the report of
    // what it had is the one thing refused, its lease is answered, and the
    // message waits to run again as its next attempt.
    restarted(&f, 4, false).await;
    let stale = progress(&f, "run:next", 1, E::Starting, None, f.now + 9).await;
    assert_eq!(
        stale.unwrap_err().code,
        "cloud_task_progress_runtime_fenced"
    );
    asked(&f, f.now + 9).await.unwrap();
    assert_eq!(attempt(&f, "run:next").await["state"], "outcome-unknown");
    let old = record(&f, "m:run:next").await;
    assert_eq!((old.state, old.attempt), (w::MessageState::Accepted, 2));
    f.close().await;
}

/// The server took a turn's start and the runtime starts again before it
/// launched the agent. A started attempt is never run again by itself: the
/// new process is told the attempt is over, the message shows Retry on the
/// same attempt, it is not handed out again, and what waits behind it runs.
/// The same process asking again, its answer lost, is told to go on.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_runtime_that_restarts_after_its_start_was_taken_does_not_run_the_turn() {
    let f = idle().await;
    restarted(&f, 1, true).await;
    send(&f, run("run:taken", &[]), f.now).await.unwrap();
    starts(&f, "run:taken", f.now).await;
    // It asks before it launches, and again when it did not hear the answer.
    for _ in 0..2 {
        let go = says(&f, "run:taken", 2, E::Running, None, Some(false), f.now + 1)
            .await
            .unwrap();
        assert_eq!(go["state"], "running");
        assert!(go["terminal"].is_null(), "the same process may launch");
    }
    send(&f, queue("m2", "And then this"), f.now + 2)
        .await
        .unwrap();

    // Killed before the launch. The process that starts in its place asks
    // for the start it finds, before it asks for anything else.
    restarted(&f, 2, true).await;
    let over = says(&f, "run:taken", 3, E::Running, None, Some(false), f.now + 3)
        .await
        .unwrap();
    assert_eq!(over["terminal"], true, "it must not launch: {over}");
    let taken = record(&f, "m:run:taken").await;
    assert_eq!(
        (taken.state, taken.attempt),
        (w::MessageState::Interrupted, 1)
    );
    assert!(taken.notice_open && taken.can_retry, "it shows Retry");
    assert_eq!(attempt(&f, "run:taken").await["state"], "outcome-unknown");

    // Nothing hands it out again; the message behind it runs.
    drain(&f, f.now + 4).await;
    let states = [E::Starting, E::Running, E::Completed];
    execute(&f.control, "m2:1", &states, f.now + 5).await;
    assert_eq!(shown(&f, "m2").await.0, w::MessageState::Finished);
    drain(&f, f.now + 6).await;
    assert!(lease(&f, f.now + 6).await.is_empty());
    let still = record(&f, "m:run:taken").await;
    assert_eq!(
        (still.state, still.attempt),
        (w::MessageState::Interrupted, 1)
    );

    // The same when the new process asks for work first: the turn it would
    // have confirmed is over by then.
    send(&f, run("run:leased-first", &[]), f.now + 7)
        .await
        .unwrap();
    runs_idle(&f, "run:leased-first", f.now + 7).await;
    restarted(&f, 3, true).await;
    assert!(lease(&f, f.now + 8).await.is_empty());
    let over = says(
        &f,
        "run:leased-first",
        3,
        E::Running,
        None,
        Some(false),
        f.now + 8,
    )
    .await
    .unwrap();
    assert_eq!(over["terminal"], true);
    let first = record(&f, "m:run:leased-first").await;
    assert_eq!(
        (first.state, first.attempt),
        (w::MessageState::Interrupted, 1)
    );
    assert!(first.notice_open && first.can_retry);
    f.close().await;
}

/// The other side of the restart: a turn whose start the server never took
/// runs exactly once after its computer started again. Carried by the new
/// process it is the same attempt; given up by it, it is the next attempt,
/// by itself, once; and a receipt from before the restart changes neither.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_runtime_that_restarts_before_its_start_was_taken_runs_the_turn_once() {
    let f = idle().await;
    restarted(&f, 1, true).await;
    let lost = Some("runtime-process-lost");
    let done = [E::Starting, E::Running, E::Completed];

    // Carried: the new process asks for the start, and is told to go on.
    send(&f, run("run:carried", &[]), f.now).await.unwrap();
    starts(&f, "run:carried", f.now).await;
    restarted(&f, 2, true).await;
    let go = says(
        &f,
        "run:carried",
        2,
        E::Running,
        None,
        Some(false),
        f.now + 1,
    )
    .await
    .unwrap();
    assert_eq!(go["state"], "running");
    assert!(go["terminal"].is_null());
    assert!(
        lease(&f, f.now + 1).await.is_empty(),
        "not handed out twice"
    );
    progress(&f, "run:carried", 3, E::Completed, None, f.now + 2)
        .await
        .unwrap();
    let carried = record(&f, "m:run:carried").await;
    assert_eq!(
        (carried.state, carried.attempt),
        (w::MessageState::Finished, 1)
    );

    // Given up: the new process says it lost it unlaunched, twice.
    send(&f, run("run:given-up", &[]), f.now + 3).await.unwrap();
    starts(&f, "run:given-up", f.now + 3).await;
    restarted(&f, 3, true).await;
    for _ in 0..2 {
        says(
            &f,
            "run:given-up",
            2,
            E::OutcomeUnknown,
            lost,
            Some(false),
            f.now + 4,
        )
        .await
        .unwrap();
    }
    let again = record(&f, "m:run:given-up").await;
    assert_eq!((again.state, again.attempt), (w::MessageState::Accepted, 2));
    assert!(!again.notice_open && !again.can_retry, "never Retry");
    drain(&f, f.now + 5).await;
    execute(&f.control, "m:run:given-up:2", &done, f.now + 6).await;
    drain(&f, f.now + 7).await;
    assert!(lease(&f, f.now + 7).await.is_empty(), "never two");
    let ran = record(&f, "m:run:given-up").await;
    assert_eq!((ran.state, ran.attempt), (w::MessageState::Finished, 2));

    // Taken and never answered for: the receipt of the old start is stale,
    // and the command is handed to the new one, once, as the same attempt.
    send(&f, run("run:unanswered", &[]), f.now + 8)
        .await
        .unwrap();
    let old = lease(&f, f.now + 8).await;
    assert_eq!(old.len(), 1);
    restarted(&f, 4, true).await;
    let receipt = zuse_protocol::cloud_commands::RuntimeAcknowledgment {
        command_id: "run:unanswered".into(),
        lease_token: old[0].lease_token.clone(),
        fingerprint: old[0].command.fingerprint.clone(),
        state: zuse_protocol::cloud_commands::AcknowledgmentState::OutcomeUnknown,
        category: Some("runtime-process-lost-before-terminal-ack".into()),
        result_iv: None,
        result_ciphertext: None,
    };
    let stale = f
        .control
        .command_ack(WS, "runtime-fixture", &receipt, f.now + 9)
        .await;
    assert!(stale.is_err(), "a receipt of the old start is not taken");
    execute(&f.control, "run:unanswered", &done, f.now + 10).await;
    assert!(lease(&f, f.now + 11).await.is_empty());
    let once = record(&f, "m:run:unanswered").await;
    assert_eq!((once.state, once.attempt), (w::MessageState::Finished, 1));
    f.close().await;
}

/// A computer that is there, took a command and never answers for it: the
/// end of its lease ends nothing, and no report ever comes. The conversation
/// is not busy for ever: the computer is put to sleep when it has been quiet
/// for the longest a computer may be, the attempt ends with it, and the
/// message, never started, runs again by itself, once.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_computer_that_never_answers_for_a_command_it_took_does_not_keep_the_conversation_busy() {
    let mut f = idle().await;
    std::sync::Arc::get_mut(&mut f.control)
        .unwrap()
        .creation_accounts = vec!["user-test".to_owned()].into();
    restarted(&f, 1, true).await;
    send(&f, run("run:silent", &[]), f.now).await.unwrap();
    let taken = lease(&f, f.now).await;
    assert_eq!(taken.len(), 1);
    // Its lease ends: nothing is over, and nothing else is handed out.
    let ended = taken[0].lease_deadline;
    assert!(lease(&f, ended + 1).await.is_empty());
    assert_eq!(attempt(&f, "run:silent").await["state"], "queued");
    assert_eq!(record(&f, "m:run:silent").await.attempt, 1);

    // The longest a quiet computer stays awake, its runtime alive throughout.
    let later = f.now + f.control.max_quiet_awake_ms() + 3_600_000 + 600_000;
    sqlx::query("UPDATE api_cloud_workspaces SET state='ready',runtime_state='online',request_config=jsonb_set(request_config,'{runtimeCredentialExpiresAtMs}',to_jsonb($2::bigint)) WHERE workspace_id=$1")
        .bind(WS).bind(later + 60_000).execute(&f.pool).await.unwrap();
    assert!(f.control.backstop_sleep_once(later).await.unwrap());
    // The pause completes: what the computer still held is over with it.
    let op: String = sqlx::query_scalar("SELECT operation_id FROM zuse_rust_lifecycle_operations WHERE workspace_id=$1 AND action='pause' ORDER BY created_at DESC LIMIT 1")
        .bind(WS).fetch_one(&f.pool).await.unwrap();
    sleep(&f, &op, "paused").await;
    let mut tx = f.pool.begin().await.unwrap();
    let woke = f
        .control
        .wake_when_paused_tx(&mut tx, WS, &op, later + 1)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let left = attempt(&f, "run:silent").await;
    assert_eq!(
        (&left["state"], &left["error_code"]),
        (&json!("outcome-unknown"), &json!("runtime-process-lost"))
    );
    let again = record(&f, "m:run:silent").await;
    assert_eq!(again.attempt, 2, "it runs again by itself");
    assert!(!again.notice_open && !again.can_retry, "never Retry");
    assert_eq!(stored(&f, "m:run:silent").await["state"], "queued");
    assert_eq!(
        count(&f, "SELECT count(*) FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND command_id='run:silent' AND state IN ('queued','starting','running','waiting-input')").await,
        0,
        "the attempt is not left open on the sleeping computer"
    );
    assert_eq!(
        count(&f, "SELECT count(*) FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND command_id='run:silent' AND state='outcome-unknown'").await,
        1,
        "its delivery is over too, and holds nothing back"
    );
    // The message wakes its computer, once.
    assert!(woke);
    assert_eq!(wakes(&f).await, 1);
    f.close().await;
}

/// MSG-10: what ended on the server while its computer was away never runs on
/// its return: the computer asks first, and is told.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_message_that_ended_while_its_computer_was_away_is_not_reopened() {
    let f = idle().await;
    restarted(&f, 1, true).await;
    send(&f, run("run:away", &[]), f.now).await.unwrap();
    execute(&f.control, "run:away", &[E::Starting], f.now).await;
    let mut conn = f.application.acquire().await.unwrap();
    t::lost_tx(&mut conn, WS, t::Lost::ProcessGone, f.now + 1)
        .await
        .unwrap();
    drop(conn);
    restarted(&f, 2, true).await;
    let answer = progress(&f, "run:away", 2, E::Starting, None, f.now + 2)
        .await
        .unwrap();
    assert_eq!(answer["terminal"], true);
    assert_eq!(answer["superseded"], true);
    assert_eq!(answer["state"], "outcome-unknown");
    f.close().await;
}

/// Flow 18 (I4): the runtime is killed in the middle of a turn that has
/// acted. Running it again could repeat what it did, so the server leaves it
/// interrupted with Retry and its files; what was sent after it runs, and the
/// conversation goes idle. A person's Retry is its next attempt, told that
/// the one before was cut off.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn flow_18_runtime_killed_mid_turn() {
    use super::asset_release::upload;
    let f = idle().await;
    restarted(&f, 1, true).await;
    let file = upload(&f.control, "m1", f.now).await;
    let kept = |file: &Value| f.objects.keys(file["assetId"].as_str().unwrap());
    let lost = Some("runtime-process-lost");
    send(&f, run("run:m1", &[&file]), f.now).await.unwrap();
    runs_idle(&f, "run:m1", f.now).await;
    assert_eq!(attempt(&f, "run:m1").await["acted"], false);
    // Its first tool call.
    says(&f, "run:m1", 3, E::Running, None, Some(true), f.now + 1)
        .await
        .unwrap();
    // What it did is never undone by a later report, and a report sent twice
    // is one report.
    for _ in 0..2 {
        says(&f, "run:m1", 4, E::Running, None, Some(false), f.now + 2)
            .await
            .unwrap();
    }
    assert_eq!(attempt(&f, "run:m1").await["acted"], true);
    send(&f, queue("m2", "And then this"), f.now + 3)
        .await
        .unwrap();
    assert_eq!(
        shown(&f, "m2").await,
        (w::MessageState::Held, Some("turn-running".into()))
    );

    // Killed: the runtime that starts in its place reports the turn lost.
    says(
        &f,
        "run:m1",
        5,
        E::OutcomeUnknown,
        lost,
        Some(true),
        f.now + 4,
    )
    .await
    .unwrap();
    let interrupted = |m1: &MessageRecord| {
        assert_eq!((m1.state, m1.attempt), (w::MessageState::Interrupted, 1));
        assert!(m1.notice_open && m1.can_retry, "it shows Retry at once");
    };
    interrupted(&record(&f, "m:run:m1").await);
    f.control
        .sweep_asset_releases_once(f.now + 4)
        .await
        .unwrap();
    assert_eq!(kept(&file), 2, "Retry needs its files");

    // Nothing runs, so what waited behind it goes.
    drain(&f, f.now + 5).await;
    let states = [E::Starting, E::Running, E::Completed];
    execute(&f.control, "m2:1", &states, f.now + 6).await;
    assert_eq!(shown(&f, "m2").await.0, w::MessageState::Finished);
    // The conversation is idle, and M1 still only offers Retry.
    drain(&f, f.now + 7).await;
    assert!(lease(&f, f.now + 7).await.is_empty());
    assert!(waiting(&f).await.is_empty());
    assert_eq!(count(&f, "SELECT count(*) FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND state IN ('queued','starting','running','waiting-input')").await, 0);
    interrupted(&record(&f, "m:run:m1").await);
    assert_eq!(kept(&file), 2);

    // A person's Retry: attempt 2, waiting like any message.
    let reply = send(&f, retry("retry-m1", "m:run:m1"), f.now + 8)
        .await
        .unwrap();
    assert_eq!(reply["message"]["attempt"], 2);
    let again = record(&f, "m:run:m1").await;
    assert_eq!(again.attempt, 2);
    assert!(!again.notice_open && !again.can_retry);
    assert_eq!(waiting(&f).await, ["m:run:m1"]);
    drain(&f, f.now + 9).await;
    let second = sealed(&f, "m:run:m1:2").await;
    assert_eq!(second["payload"]["messageId"], "m:run:m1");
    assert_eq!(second["runtimeBinding"]["cutOff"], true);
    assert_eq!(
        second["runtimeBinding"]["attachments"][0]["assetId"],
        file["assetId"]
    );
    execute(&f.control, "m:run:m1:2", &states, f.now + 10).await;
    let done = record(&f, "m:run:m1").await;
    assert_eq!((done.state, done.attempt), (w::MessageState::Finished, 2));
    assert_eq!(kept(&file), 0, "finished: nothing asks for them again");
    f.close().await;
}

/// Flow 18b (I4, I5): the runtime is killed before the turn did anything: it
/// says it had not acted and never reported running, or told of no start. The server runs the
/// message again by itself, ahead of everything that waits, at most three
/// times; then a person decides. It stays one message.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn flow_18b_killed_before_it_acted() {
    let lost = Some("runtime-process-lost");
    let acted = Some(false);
    for told in [true, false] {
        let f = idle().await;
        restarted(&f, 1, true).await;
        // M1 waited its turn once, so it is not first by where it stood.
        send(&f, queue("m1", "First"), f.now).await.unwrap();
        drain(&f, f.now + 1).await;
        let mut now = f.now;
        let mut command = "m1:1".to_owned();
        for n in 1..=4_i64 {
            now += 10;
            let first = sealed(&f, &command).await;
            assert_eq!(first["payload"]["messageId"], "m1");
            execute(&f.control, &command, &[], now).await;
            if told {
                says(&f, &command, 1, E::Starting, None, acted, now)
                    .await
                    .unwrap();
            }
            if n == 1 {
                // Two wait behind it, the later one moved to the front.
                send(&f, queue("m2", "Second"), now).await.unwrap();
                send(&f, queue("m3", "Third"), now).await.unwrap();
                let front = w::Request {
                    command_id: "move-m3".into(),
                    session_id: SESSION.into(),
                    wake: w::WakePolicy::PreserveSleep,
                    action: w::Action::Move {
                        queue_id: "m3".into(),
                        revision: 1,
                        to_index: 0,
                    },
                };
                send(&f, front, now).await.unwrap();
                assert_eq!(waiting(&f).await, ["m3", "m2"]);
            }
            says(&f, &command, 3, E::OutcomeUnknown, lost, acted, now + 1)
                .await
                .unwrap();
            let next = record(&f, "m1").await;
            if n <= 3 {
                assert_eq!(
                    (next.state, i64::from(next.attempt)),
                    (w::MessageState::Accepted, n + 1),
                    "told {told} attempt {n}"
                );
                assert_eq!(next.retry_cause.as_deref(), lost);
                assert!(!next.notice_open && !next.can_retry);
                assert_eq!(waiting(&f).await, ["m1", "m3", "m2"], "told {told} {n}");
                drain(&f, now + 2).await;
                command = format!("m1:{}", n + 1);
                assert_eq!(attempt(&f, &command).await["state"], "queued");
                assert_eq!(waiting(&f).await, ["m3", "m2"]);
            } else {
                assert_eq!(
                    (next.state, next.attempt),
                    (w::MessageState::Interrupted, 4),
                    "told {told}"
                );
                assert!(next.notice_open && next.can_retry);
            }
        }
        // 0.29.4 sees one message, the last attempt, and offers its own Retry.
        let shown = admission(&f, "m1").await;
        assert_eq!(shown["commandId"], "m1:4");
        assert_eq!(shown["unknownReviewed"], false);
        // The conversation is not held up by it.
        drain(&f, now + 2).await;
        execute(&f.control, "m3:1", &[E::Starting, E::Completed], now + 3).await;

        // A person's Retry, pressed twice, is one more attempt, ahead of M2.
        for id in ["retry-1", "retry-2"] {
            let reply = send(&f, retry(id, "m1"), now + 5).await.unwrap();
            assert_eq!(reply["message"]["attempt"], 5);
        }
        assert_eq!(waiting(&f).await, ["m1", "m2"]);
        drain(&f, now + 6).await;
        assert_eq!(attempt(&f, "m1:5").await["state"], "queued");
        execute(&f.control, "m1:5", &[E::Starting, E::Completed], now + 7).await;
        let done = record(&f, "m1").await;
        assert_eq!((done.state, done.attempt), (w::MessageState::Finished, 5));
        assert_eq!(
            send(&f, retry("retry-3", "m1"), now + 8)
                .await
                .unwrap_err()
                .code,
            "cloud_task_message_not_retryable"
        );
        f.close().await;
    }
}

/// Finding 13 (I4): a turn that reported running is never run again by itself,
/// whatever it last said of `acted`. The report that says it acted can be
/// lost with the computer, and nothing makes the computer wait for the
/// server's answer before its agent's first tool call, so "has not acted" is
/// not proof once the turn runs.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_turn_that_ran_is_not_run_again_by_itself_though_it_said_it_had_not_acted() {
    let f = idle().await;
    restarted(&f, 1, true).await;
    send(&f, run("run:m1", &[]), f.now).await.unwrap();
    runs_idle(&f, "run:m1", f.now).await;
    send(&f, queue("m2", "And then this"), f.now + 1)
        .await
        .unwrap();
    // Its first tool call ran; the report of it never arrived.
    let lost = Some("runtime-process-lost");
    says(
        &f,
        "run:m1",
        3,
        E::OutcomeUnknown,
        lost,
        Some(false),
        f.now + 2,
    )
    .await
    .unwrap();
    let m1 = record(&f, "m:run:m1").await;
    assert_eq!((m1.state, m1.attempt), (w::MessageState::Interrupted, 1));
    assert!(m1.notice_open && m1.can_retry);
    drain(&f, f.now + 3).await;
    execute(&f.control, "m2:1", &[E::Starting, E::Completed], f.now + 4).await;
    assert_eq!(shown(&f, "m2").await.0, w::MessageState::Finished);
    f.close().await;
}

/// Finding 11 (I5): two messages lost one after the other run again in the
/// order they were sent, both ahead of what waited behind them.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn messages_lost_one_after_the_other_run_again_in_the_order_they_were_sent() {
    let f = idle().await;
    restarted(&f, 1, true).await;
    let lost = Some("runtime-process-lost");
    send(&f, run("run:m1", &[]), f.now).await.unwrap();
    send(&f, run("run:m2", &[]), f.now + 1).await.unwrap();
    send(&f, queue("m3", "Third"), f.now + 2).await.unwrap();
    // M1 is taken and lost with its computer.
    execute(&f.control, "run:m1", &[], f.now + 3).await;
    says(
        &f,
        "run:m1",
        1,
        E::OutcomeUnknown,
        lost,
        Some(false),
        f.now + 3,
    )
    .await
    .unwrap();
    // The next start is given M2, and is lost with it too.
    execute(&f.control, "run:m2", &[], f.now + 4).await;
    assert_eq!(waiting(&f).await, ["m:run:m1", "m3"]);
    says(
        &f,
        "run:m2",
        1,
        E::OutcomeUnknown,
        lost,
        Some(false),
        f.now + 5,
    )
    .await
    .unwrap();
    assert_eq!(waiting(&f).await, ["m:run:m1", "m:run:m2", "m3"]);
    f.close().await;

    // A person's Retry of one sent before them all goes ahead of them.
    let f2 = idle().await;
    restarted(&f2, 1, true).await;
    send(&f2, run("run:m0", &[]), f2.now).await.unwrap();
    execute(
        &f2.control,
        "run:m0",
        &[E::Starting, E::Running, E::Failed],
        f2.now,
    )
    .await;
    send(&f2, run("run:m1", &[]), f2.now + 1).await.unwrap();
    starts(&f2, "run:m1", f2.now + 1).await;
    send(&f2, queue("m2", "Second"), f2.now + 2).await.unwrap();
    let lost = Some("runtime-process-lost");
    says(
        &f2,
        "run:m1",
        3,
        E::OutcomeUnknown,
        lost,
        Some(false),
        f2.now + 3,
    )
    .await
    .unwrap();
    assert_eq!(waiting(&f2).await, ["m:run:m1", "m2"]);
    send(&f2, retry("retry-m0", "m:run:m0"), f2.now + 4)
        .await
        .unwrap();
    assert_eq!(waiting(&f2).await, ["m:run:m0", "m:run:m1", "m2"]);
    f2.close().await;
}

/// Finding 9 (I7): the seven days after which an unsent upload goes do not
/// apply to a file a message that is not over names: one that waits, one
/// sealed for its computer, one that shows Retry. Each goes when its message
/// is over.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_file_outlives_seven_days_while_a_message_that_is_not_over_names_it() {
    use super::asset_release::upload;
    let f = idle().await;
    restarted(&f, 1, true).await;
    let kept = |file: &Value| f.objects.keys(file["assetId"].as_str().unwrap());
    let unsent = upload(&f.control, "unsent", f.now).await;
    // Shows Retry.
    let shows = upload(&f.control, "shows", f.now).await;
    send(&f, run("run:lost", &[&shows]), f.now).await.unwrap();
    execute(&f.control, "run:lost", &[E::Starting, E::Running], f.now).await;
    let lost = Some("runtime-process-lost");
    progress(&f, "run:lost", 3, E::OutcomeUnknown, lost, f.now + 1)
        .await
        .unwrap();
    assert!(record(&f, "m:run:lost").await.can_retry);
    // Sealed for its computer, which has not asked for it.
    let sealed = upload(&f.control, "sealed", f.now).await;
    send(&f, run("run:sealed", &[&sealed]), f.now + 2)
        .await
        .unwrap();
    // Waits behind that.
    let waits = upload(&f.control, "waits", f.now).await;
    let mut request = queue("waits", "Read it");
    if let w::Action::Queue { input, .. } = &mut request.action {
        input.attachments = vec![serde_json::from_value(waits.clone()).unwrap()];
    }
    send(&f, request, f.now + 3).await.unwrap();

    // Seven days after the uploads.
    sqlx::query(
        "UPDATE zuse_rust_launch_assets SET created_at=created_at-$2-1 WHERE workspace_id=$1",
    )
    .bind(WS)
    .bind(crate::runtime::assets::UNDELIVERED_ASSET_TTL_MS)
    .execute(&f.pool)
    .await
    .unwrap();
    f.control
        .sweep_asset_releases_once(f.now + 4)
        .await
        .unwrap();
    assert_eq!(kept(&unsent), 0, "nobody sent it");
    for (name, file) in [
        ("shows Retry", &shows),
        ("sealed", &sealed),
        ("waits", &waits),
    ] {
        assert_eq!(kept(file), 2, "{name}: to be kept past seven days");
    }
    assert!(record(&f, "m:run:lost").await.can_retry);

    // Each goes when its message is over.
    dismiss(&f, "dismiss-lost", "m:run:lost", f.now + 5).await;
    f.control
        .sweep_asset_releases_once(f.now + 5)
        .await
        .unwrap();
    assert_eq!(kept(&shows), 0, "dismissed");
    let states = [E::Starting, E::Running, E::Completed];
    execute(&f.control, "run:sealed", &states, f.now + 6).await;
    assert_eq!(kept(&sealed), 0, "finished");
    drain(&f, f.now + 7).await;
    execute(&f.control, "waits:1", &states, f.now + 8).await;
    assert_eq!(kept(&waits), 0, "finished");
    f.close().await;
}

/// Flow 18 on runtimes from before `acted`. One that does not say whether a
/// running turn acted is read as "it did": the message ends at Retry, as in
/// flow 18. So does one on a runtime from before the message lifecycle, also
/// when no start was heard of
/// (`what_a_released_computer_took_is_never_run_again_by_itself`).
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn flow_18_old_runtime() {
    let lost = Some("runtime-process-lost");
    let f = idle().await;
    restarted(&f, 1, true).await;
    send(&f, run("run:m1", &[]), f.now).await.unwrap();
    execute(&f.control, "run:m1", &[E::Starting, E::Running], f.now).await;
    assert!(attempt(&f, "run:m1").await["acted"].is_null());
    send(&f, queue("m2", "And then this"), f.now + 1)
        .await
        .unwrap();
    progress(&f, "run:m1", 3, E::OutcomeUnknown, lost, f.now + 2)
        .await
        .unwrap();
    let m1 = record(&f, "m:run:m1").await;
    assert_eq!((m1.state, m1.attempt), (w::MessageState::Interrupted, 1));
    assert!(m1.notice_open && m1.can_retry);
    drain(&f, f.now + 3).await;
    execute(&f.control, "m2:1", &[E::Starting, E::Completed], f.now + 4).await;
    assert_eq!(shown(&f, "m2").await.0, w::MessageState::Finished);
    drain(&f, f.now + 5).await;
    assert!(lease(&f, f.now + 5).await.is_empty());
    assert_eq!(
        record(&f, "m:run:m1").await.state,
        w::MessageState::Interrupted
    );

    // Before the message lifecycle. One it had started is not run again
    // without a person.
    restarted(&f, 2, false).await;
    let mut now = f.now + 10;
    send(&f, run("run:began", &[]), now).await.unwrap();
    execute(&f.control, "run:began", &[E::Starting, E::Running], now).await;
    restarted(&f, 3, false).await;
    assert!(lease(&f, now + 1).await.is_empty());
    let began = record(&f, "m:run:began").await;
    assert_eq!(
        (began.state, began.attempt),
        (w::MessageState::Interrupted, 1)
    );
    assert!(began.notice_open && began.can_retry);

    f.close().await;
}

/// I4 on the computers that are out there. A released runtime starts its agent
/// before the server hears of a start, so a message it took may have been
/// worked on, answered for or not: it ends at Retry, also when the computer
/// comes back on software that would keep it. A message that waits while its
/// computer is away was handed to nobody and runs on whatever comes back. One
/// taken by today's runtime is judged as that runtime's, also by a computer
/// that comes back on older software.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn what_a_released_computer_took_is_never_run_again_by_itself() {
    let f = idle().await;
    let (mut now, mut generation) = (f.now, 1);
    for (took, returns) in [(false, false), (false, true), (true, false), (true, true)] {
        for answered in [true, false] {
            let case = format!("taken by today's: {took}, back on it: {returns}, {answered}");
            now += 100;
            generation += 2;
            let command = format!("run:{generation}");
            let id = format!("m:{command}");
            restarted(&f, generation, took).await;
            send(&f, run(&command, &[]), now).await.unwrap();
            if answered && took {
                starts(&f, &command, now).await;
            } else if answered {
                execute(&f.control, &command, &[E::Starting], now).await;
            } else {
                assert_eq!(lease(&f, now).await.len(), 1, "{case}");
            }
            send(&f, queue(&format!("next:{generation}"), "Next"), now)
                .await
                .unwrap();

            restarted(&f, generation + 1, returns).await;
            let again = lease(&f, now + 1).await;
            let left = record(&f, &id).await;
            let mut waits = "next";
            if took && returns {
                // Still that computer's: handed out again, or its own to run.
                assert_eq!(left.attempt, 1, "{case}");
                assert_eq!(again.len(), usize::from(!answered), "{case}");
                let mut said = vec![(2, E::Running), (3, E::Completed)];
                if !answered {
                    said.insert(0, (1, E::Starting));
                }
                for (revision, state) in said {
                    says(&f, &command, revision, state, None, Some(false), now + 2)
                        .await
                        .unwrap();
                }
            } else if took {
                assert!(again.is_empty(), "{case}");
                assert_eq!(
                    (left.state, left.attempt),
                    (w::MessageState::Accepted, 2),
                    "{case}"
                );
                waits = "again";
            } else {
                assert!(again.is_empty(), "{case}");
                assert_eq!(
                    (left.state, left.attempt),
                    (w::MessageState::Interrupted, 1),
                    "{case}"
                );
                assert!(left.notice_open && left.can_retry, "{case}");
                assert_eq!(attempt(&f, &command).await["state"], "outcome-unknown");
            }
            if waits == "again" {
                // An older computer refuses a message id it has seen.
                drain(&f, now + 3).await;
                let next = format!("{id}:2");
                assert_eq!(
                    sealed(&f, &next).await["payload"]["messageId"],
                    next.as_str()
                );
                execute(&f.control, &next, &[E::Starting, E::Completed], now + 3).await;
            }
            // Handed to nobody when its computer went away: it runs.
            drain(&f, now + 4).await;
            let next = format!("next:{generation}");
            let command = format!("{next}:1");
            execute(&f.control, &command, &[E::Starting, E::Completed], now + 4).await;
            let next = record(&f, &next).await;
            assert_eq!(
                (next.state, next.attempt),
                (w::MessageState::Finished, 1),
                "{case}"
            );
            if !took {
                // A person's Retry is the only way on, and works.
                send(&f, retry(&format!("retry:{generation}"), &id), now + 5)
                    .await
                    .unwrap();
                drain(&f, now + 6).await;
                let again = format!("{id}:2");
                execute(&f.control, &again, &[E::Starting, E::Completed], now + 6).await;
                let done = record(&f, &id).await;
                assert_eq!(
                    (done.state, done.attempt),
                    (w::MessageState::Finished, 2),
                    "{case}"
                );
            }
        }
    }
    f.close().await;
}

/// The server before this one wrote nothing down when a computer took a
/// message, nor when its turn started. Such an attempt, lost after the server
/// was updated, may have worked: it ends at Retry on every computer.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn an_attempt_the_previous_server_handed_out_is_never_run_again_by_itself() {
    let f = idle().await;
    let mut generation = 1;
    for (state, returns) in [
        ("queued", true),
        ("starting", true),
        ("running", true),
        ("queued", false),
        ("starting", false),
        ("running", false),
    ] {
        generation += 2;
        let now = f.now + generation * 100;
        let command = format!("run:{generation}");
        restarted(&f, generation, true).await;
        send(&f, run(&command, &[]), now).await.unwrap();
        lease(&f, now).await;
        sqlx::query("UPDATE zuse_rust_task_command_execution SET state=$2,acted=NULL,started_at=NULL,delivered_at=NULL WHERE command_id=$1")
            .bind(&command).bind(state).execute(&f.pool).await.unwrap();
        restarted(&f, generation + 1, returns).await;
        assert!(lease(&f, now + 1).await.is_empty(), "{state} {returns}");
        let left = record(&f, &format!("m:{command}")).await;
        assert_eq!(
            (left.state, left.attempt),
            (w::MessageState::Interrupted, 1),
            "{state} {returns}"
        );
        assert!(left.notice_open && left.can_retry, "{state} {returns}");
    }
    f.close().await;
}

/// MSG-15: a message sent while its computer restarts takes the turn first, as
/// a steer with nothing left to join. The interrupted one waits behind it, and
/// the end of that turn tells the computer to ask for work again: by itself it
/// would only ask a minute later.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn an_interrupted_message_runs_right_after_the_turn_that_overtook_it() {
    let f = idle().await;
    restarted(&f, 1, true).await;
    send(&f, run("run:cut", &[]), f.now).await.unwrap();
    starts(&f, "run:cut", f.now + 1).await;
    let steer = serde_json::from_value(json!({"commandId":"steer:next","sessionId":SESSION,"action":{"type":"submit","messageId":"m:steer:next","payload":{"kind":"steer","messageId":"m:steer:next","prompt":"and this"}}})).unwrap();
    send(&f, steer, f.now + 2).await.unwrap();
    assert_eq!(
        lease(&f, f.now + 3).await.len(),
        1,
        "the steer is handed out"
    );
    let lost = Some("runtime-process-lost");
    says(
        &f,
        "run:cut",
        3,
        E::OutcomeUnknown,
        lost,
        Some(false),
        f.now + 4,
    )
    .await
    .unwrap();
    drain(&f, f.now + 5).await;
    assert_eq!(
        attempt(&f, "m:run:cut:2").await,
        Value::Null,
        "it waits for the one that is on its way"
    );
    for (revision, state) in [(1, E::Starting), (2, E::Running)] {
        progress(&f, "steer:next", revision, state, None, f.now + 6)
            .await
            .unwrap();
    }
    assert!(lease(&f, f.now + 7).await.is_empty(), "one turn at a time");

    let before = f.control.mailbox_revision(WS).await.unwrap();
    progress(&f, "steer:next", 3, E::Completed, None, f.now + 8)
        .await
        .unwrap();
    assert!(
        f.control.mailbox_revision(WS).await.unwrap() > before,
        "the computer is told to ask again"
    );
    drain(&f, f.now + 9).await;
    let next = lease(&f, f.now + 9).await;
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].command.command_id, "m:run:cut:2");
    f.close().await;
}

/// A computer that could not reach the server to have its turn's start taken
/// gives the turn up when its lease ends, unlaunched, and says so in its
/// receipt. The server never took a start, so the message runs again by
/// itself. One a person stopped while it waited does not.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_turn_whose_start_the_server_never_took_runs_again_by_itself() {
    let f = idle().await;
    restarted(&f, 1, true).await;
    let cases = [
        (
            "unstarted",
            "runtime-process-lost-before-terminal-ack",
            true,
        ),
        ("stopped", "stopped-during-input-preparation", false),
    ];
    let mut now = f.now;
    for (case, category, again) in cases {
        now += 100;
        let command = format!("run:{case}");
        let message = format!("m:{command}");
        send(&f, run(&command, &[]), now).await.unwrap();
        let leased = lease(&f, now).await;
        assert_eq!(leased.len(), 1, "{case}");
        let receipt = zuse_protocol::cloud_commands::RuntimeAcknowledgment {
            command_id: command.clone(),
            lease_token: leased[0].lease_token.clone(),
            fingerprint: leased[0].command.fingerprint.clone(),
            state: zuse_protocol::cloud_commands::AcknowledgmentState::OutcomeUnknown,
            category: Some(category.into()),
            result_iv: None,
            result_ciphertext: None,
        };
        f.control
            .command_ack(WS, "runtime-fixture", &receipt, now + 1)
            .await
            .unwrap();
        assert!(attempt(&f, &command).await["started_at"].is_null());
        let left = record(&f, &message).await;
        if again {
            assert_eq!(
                (left.state, left.attempt),
                (w::MessageState::Accepted, 2),
                "{case}"
            );
            assert!(!left.notice_open && !left.can_retry, "{case}");
            drain(&f, now + 2).await;
            let next = format!("{message}:2");
            execute(&f.control, &next, &[E::Starting, E::Completed], now + 3).await;
        } else {
            assert_eq!(
                (left.state, left.attempt),
                (w::MessageState::Interrupted, 1),
                "{case}"
            );
            assert!(left.can_retry, "{case}");
        }
    }
    f.close().await;
}

/// The computer's word that it gave a turn up unlaunched may reach the server
/// only after the turn's lease ended. The end of a lease ends no attempt: the
/// command waits for that computer's answer, which is still taken. So the
/// message runs again by itself, once, whichever comes first, and the same
/// receipt sent again changes nothing.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_lost_unlaunched_receipt_that_comes_after_the_lease_ended_still_runs_the_message_again_once()
 {
    let f = idle().await;
    restarted(&f, 1, true).await;
    let mut now = f.now;
    for expiry_first in [true, false] {
        now += 100;
        let command = format!("run:{expiry_first}");
        let message = format!("m:{command}");
        let next = format!("{message}:2");
        send(&f, run(&command, &[]), now).await.unwrap();
        let leased = lease(&f, now).await;
        assert_eq!(leased.len(), 1, "{expiry_first}");
        let ended = leased[0].lease_deadline;
        let receipt = zuse_protocol::cloud_commands::RuntimeAcknowledgment {
            command_id: command.clone(),
            lease_token: leased[0].lease_token.clone(),
            fingerprint: leased[0].command.fingerprint.clone(),
            state: zuse_protocol::cloud_commands::AcknowledgmentState::OutcomeUnknown,
            category: Some("runtime-process-lost-before-terminal-ack".into()),
            result_iv: None,
            result_ciphertext: None,
        };
        let delivery = |f: &Fixture| {
            let pool = f.application.clone();
            let command = command.clone();
            async move {
                sqlx::query_scalar::<_, String>("SELECT state FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND command_id=$2")
                    .bind(WS).bind(command).fetch_one(&pool).await.unwrap()
            }
        };
        if expiry_first {
            // The lease ends unanswered: nothing is over, nothing runs again.
            assert!(asked(&f, ended + 1).await.unwrap().is_empty());
            assert_eq!(delivery(&f).await, "lease-expired-awaiting-fence");
            let waits = attempt(&f, &command).await;
            assert_eq!(waits["state"], "queued");
            assert_eq!(record(&f, &message).await.attempt, 1);
            f.control
                .command_ack(WS, "runtime-fixture", &receipt, ended + 2)
                .await
                .unwrap();
        } else {
            f.control
                .command_ack(WS, "runtime-fixture", &receipt, now + 1)
                .await
                .unwrap();
        }
        let left = attempt(&f, &command).await;
        assert_eq!(
            (&left["state"], &left["error_code"]),
            (&json!("outcome-unknown"), &json!("runtime-process-lost"))
        );
        let again = record(&f, &message).await;
        assert_eq!(
            (again.state, again.attempt),
            (w::MessageState::Accepted, 2),
            "{expiry_first}"
        );
        assert!(!again.notice_open && !again.can_retry, "{expiry_first}");
        // Its next attempt is leased after the first one's lease has ended,
        // and the first one's receipt comes once more.
        drain(&f, ended + 3).await;
        execute(&f.control, &next, &[E::Starting], ended + 4).await;
        f.control
            .command_ack(WS, "runtime-fixture", &receipt, ended + 5)
            .await
            .unwrap();
        assert_eq!(record(&f, &message).await.attempt, 2, "{expiry_first}");
        assert_eq!(attempt(&f, &next).await["state"], "starting");
        says(&f, &next, 2, E::Completed, None, None, ended + 6)
            .await
            .unwrap();
        assert_eq!(record(&f, &message).await.attempt, 2, "{expiry_first}");
        now = ended + 10;
    }
    f.close().await;
}

/// What must not run again by itself, though it had done nothing yet: a
/// message whose agent failed, one a person stopped, and one that had acted
/// (flow 18).
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn only_a_message_lost_with_its_computer_runs_again_by_itself() {
    let f = idle().await;
    let cases = [
        ("failed", "unknown", false),
        ("stopped", "runtime-process-lost", false),
        ("acted", "runtime-process-lost", true),
    ];
    let mut now = f.now;
    restarted(&f, 1, true).await;
    for (case, code, acted) in cases {
        now += 100;
        let command = format!("run:{case}");
        send(&f, run(&command, &[]), now).await.unwrap();
        starts(&f, &command, now).await;
        match case {
            "stopped" => {
                sqlx::query("UPDATE zuse_rust_task_command_sessions SET queue_paused=true WHERE workspace_id=$1").bind(WS).execute(&f.pool).await.unwrap();
            }
            _ => {}
        }
        says(
            &f,
            &command,
            3,
            E::OutcomeUnknown,
            Some(code),
            Some(acted),
            now + 1,
        )
        .await
        .unwrap();
        let message = format!("m:{command}");
        let left = record(&f, &message).await;
        assert_eq!(
            (left.state, left.attempt),
            (w::MessageState::Interrupted, 1),
            "{case}"
        );
        assert!(left.can_retry, "{case}");
        if case == "stopped" {
            // Asking for it again is what starts a stopped queue again.
            send(&f, retry("retry-stopped", &message), now + 2)
                .await
                .unwrap();
            assert_eq!(count(&f, "SELECT count(*) FROM zuse_rust_task_command_sessions WHERE workspace_id=$1 AND queue_paused").await, 0);
            drain(&f, now + 3).await;
            execute(
                &f.control,
                "m:run:stopped:2",
                &[E::Starting, E::Completed],
                now + 4,
            )
            .await;
        }
    }
    f.close().await;
}

async fn settings(f: &Fixture) -> SettingsView {
    f.control
        .conversation_settings(WS, &access(), SESSION)
        .await
        .unwrap()
}
/// The running computer takes an access mode with each message.
async fn per_message_access(f: &Fixture) {
    restarted(f, 1, true).await;
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{runtimeBootstrapReceipt,capabilities}',$2) WHERE workspace_id=$1")
        .bind(WS).bind(json!([w::MESSAGE_LIFECYCLE_CAPABILITY, w::MESSAGE_ACCESS_MODE_CAPABILITY]))
        .execute(&f.pool).await.unwrap();
}
fn with_access(id: &str, sandbox: &str) -> w::Request {
    let mut request = queue(id, "With its own settings");
    let w::Action::Queue { input, .. } = &mut request.action else {
        unreachable!()
    };
    input.run_selection = Some(serde_json::from_value(json!({"harness":"codex","model":"fixture","reasoning":null,"modelOptions":{},"sandbox":sandbox})).unwrap());
    request
}

/// MSG-13: the server's session row owns a conversation's settings. They
/// change only with an accepted message that carries settings; the latest
/// one wins, and a queued message keeps its own.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_conversations_settings_are_those_of_its_latest_message() {
    let f = idle().await;
    per_message_access(&f).await;

    // A turn runs; two messages wait, each with its own settings.
    send(&f, queue("first", "Go"), f.now).await.unwrap();
    drain(&f, f.now + 1).await;
    execute(&f.control, "first:1", &[E::Starting], f.now + 1).await;
    send(&f, with_access("own", "danger-full-access"), f.now + 2)
        .await
        .unwrap();
    let own = settings(&f).await;
    assert_eq!(own.changed_by.as_deref(), Some("user-test"));
    assert!(own.revision > 0 && own.fixed.is_empty());
    assert_eq!(json!(own)["settings"]["sandbox"], "danger-full-access");
    assert_eq!(history(&f).await["conversationSettings"], json!(own));
    send(&f, with_access("full", "workspace-write"), f.now + 3)
        .await
        .unwrap();
    let full = settings(&f).await;
    assert!(full.revision > own.revision);
    assert_eq!(json!(full)["settings"]["sandbox"], "workspace-write");
    // One that carries none changes none.
    send(&f, queue("follows", "Then this"), f.now + 4)
        .await
        .unwrap();
    assert_eq!(settings(&f).await, full);

    progress(&f, "first:1", 2, E::Completed, None, f.now + 5)
        .await
        .unwrap();
    drain(&f, f.now + 40_000).await;
    let run = sealed(&f, "own:1").await["payload"]["request"].clone();
    assert_eq!(run["sandbox"], "danger-full-access");
    assert_eq!(
        settings(&f).await,
        full,
        "a promotion never brings back older settings"
    );
    for (step, (ran, next)) in [("own:1", "full:1"), ("full:1", "follows:1")]
        .into_iter()
        .enumerate()
    {
        let at = f.now + 40_001 + 40_000 * step as i64;
        execute(&f.control, ran, &[E::Starting, E::Completed], at).await;
        drain(&f, at + 39_999).await;
        let run = sealed(&f, next).await["payload"]["request"].clone();
        assert_eq!(run["sandbox"], "workspace-write", "{next}");
    }
    f.close().await;
}

/// The previous server started this computer, which gave up what it had then
/// and says nothing about it. This server must not wait for it.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_computer_an_older_server_started_leaves_nothing_stuck() {
    let f = idle().await;
    restarted(&f, 1, true).await;
    send(&f, run("run:left", &[]), f.now).await.unwrap();
    execute(&f.control, "run:left", &[], f.now).await;
    restarted(&f, 2, true).await;
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=request_config-'messageRedeliveryGeneration' WHERE workspace_id=$1")
        .bind(WS).execute(&f.pool).await.unwrap();
    assert!(lease(&f, f.now + 1).await.is_empty());
    drain(&f, f.now + 2).await;
    let again = record(&f, "m:run:left").await;
    assert_eq!((again.state, again.attempt), (w::MessageState::Accepted, 2));
    let next = lease(&f, f.now + 3).await;
    assert_eq!(next[0].command.command_id, "m:run:left:2");
    f.close().await;
}

/// MSG-16 (I7): a message keeps its files until it is over: it finished, was
/// stopped, or failed or was interrupted and someone dismissed it. While it
/// shows Retry they stay, so no retry finds them gone. Files that expired end
/// the message; they never hold up the ones behind it.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn an_interrupted_message_with_files_runs_again_with_them() {
    use super::asset_release::upload;
    let f = idle().await;
    restarted(&f, 1, true).await;
    let file = upload(&f.control, "file", f.now).await;
    let kept = |file: &Value| f.objects.keys(file["assetId"].as_str().unwrap());
    let lost = Some("runtime-process-lost");
    let states = [E::Starting, E::Running, E::Completed];
    // Lost after it may have acted: it shows Retry, and keeps its files.
    send(&f, run("run:file", &[&file]), f.now).await.unwrap();
    execute(&f.control, "run:file", &[E::Starting, E::Running], f.now).await;
    assert_eq!(kept(&file), 2, "the turn may have to run again");
    progress(&f, "run:file", 3, E::OutcomeUnknown, lost, f.now + 1)
        .await
        .unwrap();
    f.control
        .sweep_asset_releases_once(f.now + 1)
        .await
        .unwrap();
    let shows = record(&f, "m:run:file").await;
    assert_eq!(shows.state, w::MessageState::Interrupted);
    assert!(shows.notice_open && shows.can_retry);
    assert_eq!(kept(&file), 2, "Retry needs it");
    send(&f, retry("retry-file", "m:run:file"), f.now + 2)
        .await
        .unwrap();
    f.control
        .sweep_asset_releases_once(f.now + 2)
        .await
        .unwrap();
    assert_eq!(kept(&file), 2, "it waits to run again");
    drain(&f, f.now + 2).await;
    let again = sealed(&f, "m:run:file:2").await;
    assert_eq!(
        again["runtimeBinding"]["attachments"][0]["assetId"],
        file["assetId"]
    );
    execute(&f.control, "m:run:file:2", &states, f.now + 3).await;
    assert_eq!(kept(&file), 0, "finished: nothing can ask for it any more");

    // Lost before it did anything: it runs again by itself, with its files.
    let file = upload(&f.control, "idle", f.now).await;
    send(&f, run("run:idle", &[&file]), f.now + 3)
        .await
        .unwrap();
    starts(&f, "run:idle", f.now + 3).await;
    says(
        &f,
        "run:idle",
        3,
        E::OutcomeUnknown,
        lost,
        Some(false),
        f.now + 3,
    )
    .await
    .unwrap();
    f.control
        .sweep_asset_releases_once(f.now + 3)
        .await
        .unwrap();
    assert_eq!(kept(&file), 2);
    drain(&f, f.now + 3).await;
    let again = sealed(&f, "m:run:idle:2").await;
    assert_eq!(
        again["runtimeBinding"]["attachments"][0]["assetId"],
        file["assetId"]
    );
    execute(&f.control, "m:run:idle:2", &states, f.now + 3).await;
    assert_eq!(kept(&file), 0);

    // Stopped by a person, and dismissed after it failed or was interrupted:
    // none runs again. A dismissed one's files stay until they expire.
    let ends = [
        ("stopped", E::Cancelled),
        ("failed", E::Failed),
        ("interrupted", E::OutcomeUnknown),
    ];
    for (name, end) in ends {
        let file = upload(&f.control, name, f.now).await;
        let command = format!("run:{name}");
        send(&f, run(&command, &[&file]), f.now + 4).await.unwrap();
        let states = [E::Starting, E::Running, end];
        execute(&f.control, &command, &states, f.now + 4).await;
        if end != E::Cancelled {
            f.control.sweep_asset_releases_once(f.now).await.unwrap();
            assert_eq!(kept(&file), 2, "Retry still needs it");
            dismiss(
                &f,
                &format!("dismiss-{name}"),
                &format!("m:{command}"),
                f.now + 5,
            )
            .await;
            f.control.sweep_asset_releases_once(f.now).await.unwrap();
            // A person may send it again as a new message, with the file.
            assert_eq!(kept(&file), 2, "{name}: dismissed");
            let expires = f.now + crate::runtime::assets::UNDELIVERED_ASSET_TTL_MS;
            f.control.sweep_asset_releases_once(expires).await.unwrap();
        }
        assert_eq!(kept(&file), 0, "{name}");
    }

    // Expired while it was interrupted: it says so and offers no Retry.
    let gone = "UPDATE zuse_rust_launch_assets SET state='released',release_reason='expired',released_at=1 WHERE workspace_id=$1 AND state='ready'";
    let file = upload(&f.control, "expired", f.now).await;
    send(&f, run("run:old", &[&file]), f.now + 6).await.unwrap();
    execute(&f.control, "run:old", &[E::Starting, E::Running], f.now + 6).await;
    sqlx::query(gone).bind(WS).execute(&f.pool).await.unwrap();
    progress(&f, "run:old", 3, E::OutcomeUnknown, lost, f.now + 7)
        .await
        .unwrap();
    let left = record(&f, "m:run:old").await;
    assert_eq!(left.state, w::MessageState::Interrupted);
    assert!(left.notice_open && !left.can_retry);
    assert_eq!(
        send(&f, retry("retry-old", "m:run:old"), f.now + 8)
            .await
            .unwrap_err()
            .code,
        "launch_asset_released"
    );

    // Expired while it waited: it fails, and the next one runs.
    let file = upload(&f.control, "waited", f.now).await;
    let mut waiting = queue("waited", "Read it");
    if let w::Action::Queue { input, .. } = &mut waiting.action {
        input.attachments = vec![serde_json::from_value(file).unwrap()];
    }
    send(&f, waiting, f.now + 9).await.unwrap();
    send(&f, queue("behind", "And this"), f.now + 9)
        .await
        .unwrap();
    sqlx::query(gone).bind(WS).execute(&f.pool).await.unwrap();
    drain(&f, f.now + 10).await;
    drain(&f, f.now + 11).await;
    let failed = record(&f, "waited").await;
    assert_eq!(failed.state, w::MessageState::Failed);
    assert!(failed.notice_open && !failed.can_retry);
    assert_eq!(shown(&f, "behind").await.0, w::MessageState::Accepted);
    f.close().await;
}

/// A request from a chat app, as its worker sends one.
fn from_chat(command: &str) -> crate::runtime::messages::NewMessage {
    crate::runtime::messages::NewMessage {
        session: SESSION.into(),
        command: command.into(),
        id: format!("{command}-message"),
        input: w::Input::text("Also update the docs".into()),
        origin: Origin::Chat,
    }
}

/// MSG-18: a request from a chat app (the one its computer was created for,
/// and a follow-up in its chat) is the server's to run again, by the same rule
/// as anyone's, and the chat app never sends it again. Lost before it did
/// anything, it runs once more and what the chat app polls reads it as on its
/// way. Lost after it acted, it is not run again: the chat app reads that and
/// tells the member.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_chat_apps_lost_turn_runs_again_only_by_the_servers_rule() {
    let lost = Some("runtime-process-lost");
    let origin = json!({"launchIntent":{"origin":"chat"}});
    let f = super::asset_release::fixture_as(&[], &access(), origin, "").await;
    paid(&f).await;
    restarted(&f, 1, true).await;
    let ran = "SELECT count(*) FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND state='completed'";
    let failed = |command: String| {
        let control = f.control.clone();
        async move {
            let status = control
                .task_command_status(WS, &access(), &command)
                .await
                .unwrap();
            crate::intern_chat::task_failed(&status)
        }
    };

    // The request its computer was created for, lost before it did anything.
    let first = format!("turn:{WS}");
    starts(&f, &launch(), f.now).await;
    says(
        &f,
        &launch(),
        3,
        E::OutcomeUnknown,
        lost,
        Some(false),
        f.now + 1,
    )
    .await
    .unwrap();
    let again = record(&f, &first).await;
    assert_eq!((again.state, again.attempt), (w::MessageState::Accepted, 2));
    assert!(!failed(launch()).await);
    drain(&f, f.now + 2).await;
    assert!(!failed(launch()).await);
    let states = [E::Starting, E::Running, E::Completed];
    execute(&f.control, &format!("{first}:2"), &states, f.now + 3).await;
    let done = record(&f, &first).await;
    assert_eq!((done.state, done.attempt), (w::MessageState::Finished, 2));
    assert!(!failed(launch()).await);
    drain(&f, f.now + 4).await;
    assert!(
        lease(&f, f.now + 4).await.is_empty(),
        "once more, not twice"
    );
    assert_eq!(count(&f, ran).await, 1);

    // A follow-up in its chat, lost after it acted. Sent again by a worker
    // pass that repeats, it is one message.
    let message = "cloud-chat-1-message";
    for _ in 0..2 {
        f.control
            .accept_message(WS, &access(), from_chat("cloud-chat-1"), f.now + 5)
            .await
            .unwrap();
    }
    drain(&f, f.now + 6).await;
    let command = stored(&f, message).await["claimed_command_id"]
        .as_str()
        .expect("sealed for the computer")
        .to_owned();
    runs_idle(&f, &command, f.now + 7).await;
    says(&f, &command, 3, E::Running, None, Some(true), f.now + 7)
        .await
        .unwrap();
    says(
        &f,
        &command,
        4,
        E::OutcomeUnknown,
        lost,
        Some(true),
        f.now + 8,
    )
    .await
    .unwrap();
    let left = record(&f, message).await;
    assert_eq!(
        (left.state, left.attempt),
        (w::MessageState::Interrupted, 1)
    );
    assert!(left.notice_open && left.can_retry);
    assert!(failed("cloud-chat-1".into()).await, "the member is told");
    drain(&f, f.now + 9).await;
    assert!(
        lease(&f, f.now + 9).await.is_empty(),
        "nobody runs it again"
    );
    assert_eq!(count(&f, ran).await, 1);
    f.close().await;
}

/// A computer from before the server took messages answers a chat app as it
/// answers an app: a refusal that says so, with nothing kept and nothing put
/// in its mailbox.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_computer_from_before_server_messages_refuses_a_chat_app_like_anyone() {
    let f = idle().await;
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=request_config-'commandDeliveryMode' WHERE workspace_id=$1")
        .bind(WS).execute(&f.pool).await.unwrap();
    let kept = "SELECT (SELECT count(*) FROM zuse_rust_task_command_queue WHERE workspace_id=$1)+(SELECT count(*) FROM zuse_rust_mailbox_commands WHERE workspace_id=$1)";
    let before = count(&f, kept).await;
    let app = send(&f, queue("old", "Hello"), f.now).await.unwrap_err();
    let chat = f
        .control
        .accept_message(WS, &access(), from_chat("cloud-chat-old"), f.now)
        .await
        .unwrap_err();
    assert_eq!(app.code, "server_command_admission_update_required");
    assert_eq!((chat.code, chat.status), (app.code, app.status));
    assert!(chat.status.is_client_error());
    assert_eq!(count(&f, kept).await, before);
    f.close().await;
}

/// MSG-17: a computer put to sleep because its runtime is gone wakes for what
/// people left waiting there, and for a turn it lost, whoever asked for it.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_forced_sleep_wakes_again_for_what_still_waits() {
    for (case, lost_origin, lifecycle, waiting, woken) in [
        // A person's message waits behind the lost turn.
        ("person", "chat", true, true, true),
        // An Intern's follow-up in its own worker thread, run again by itself.
        ("thread", "own-thread", true, false, true),
        // Another agent's message never starts this computer.
        ("agent", "thread", true, false, false),
        // An older runtime's lost turn is not run again: nobody waits.
        ("nobody", "chat", false, false, false),
    ] {
        let mut f = idle().await;
        std::sync::Arc::get_mut(&mut f.control)
            .unwrap()
            .creation_accounts = vec!["user-test".to_owned()].into();
        restarted(&f, 1, lifecycle).await;
        send(&f, run("run:lost", &[]), f.now).await.unwrap();
        sqlx::query("UPDATE zuse_rust_task_command_queue SET origin=$2 WHERE workspace_id=$1 AND message_id='m:run:lost'")
            .bind(WS).bind(lost_origin).execute(&f.pool).await.unwrap();
        if matches!(case, "thread" | "agent") {
            // It had done nothing yet: the server runs it again by itself.
            starts(&f, "run:lost", f.now).await;
        } else {
            execute(&f.control, "run:lost", &[E::Starting, E::Running], f.now).await;
        }
        if waiting {
            send(&f, queue("waits", "And then?"), f.now + 1)
                .await
                .unwrap();
        }
        // Its runtime never renewed its credential.
        let later = f.now + 3_600_000 + 600_000;
        assert!(
            f.control.backstop_sleep_once(later).await.unwrap(),
            "{case}"
        );
        // The pause completes.
        sqlx::query(
            "UPDATE zuse_rust_lifecycle_operations SET phase='paused' WHERE workspace_id=$1",
        )
        .bind(WS)
        .execute(&f.pool)
        .await
        .unwrap();
        let op: Value = sqlx::query_scalar("SELECT to_jsonb(operation_id) FROM zuse_rust_lifecycle_operations WHERE workspace_id=$1")
            .bind(WS).fetch_one(&f.pool).await.unwrap();
        sleep(&f, op.as_str().unwrap(), "paused").await;
        drain(&f, later + 40_000).await;
        assert_eq!(wakes(&f).await, i64::from(woken), "{case}");
        // Three wakes for a message: it does not go on for ever.
        for tick in 1..6 {
            sleep(&f, op.as_str().unwrap(), "paused").await;
            drain(&f, later + 40_000 + 400_000 * tick).await;
        }
        assert_eq!(wakes(&f).await, 3 * i64::from(woken), "{case}");
        f.close().await;
    }
}

/// Model finding 15: a computer the server puts to sleep by force has no turn
/// left on it, whether its runtime was there to be asked or not, and whether
/// or not the account has a plan. A message it had taken and not begun waits
/// again, and says what it waits for; a turn that ran ends, and is not run
/// again by itself; a turn the computer started itself ends and is nobody
/// else's to start. Only a question still waits for its answer.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_forced_sleep_ends_the_turn_its_computer_had() {
    use w::MessageState as S;
    let plan = Some("plan-or-credits-needed".to_owned());
    for (case, alive, reports, origin, state, held, attempt) in [
        ("taken", false, &[][..], "app", S::Held, plan.clone(), 2),
        (
            "taken, runtime alive",
            true,
            &[][..],
            "app",
            S::Held,
            plan.clone(),
            2,
        ),
        (
            "running",
            true,
            &[E::Starting, E::Running][..],
            "app",
            S::Interrupted,
            None,
            1,
        ),
        (
            "its own turn",
            false,
            &[][..],
            "self-started",
            S::Interrupted,
            None,
            1,
        ),
        (
            "its own turn, runtime alive",
            true,
            &[E::Starting][..],
            "self-started",
            S::Interrupted,
            None,
            1,
        ),
        (
            "asks",
            true,
            &[E::Starting, E::Running, E::WaitingInput][..],
            "app",
            S::Started,
            None,
            1,
        ),
    ] {
        let mut f = idle().await;
        std::sync::Arc::get_mut(&mut f.control)
            .unwrap()
            .creation_accounts = vec!["user-test".to_owned()].into();
        restarted(&f, 1, true).await;
        send(&f, run("run:had", &[]), f.now).await.unwrap();
        let message = "m:run:had";
        sqlx::query("UPDATE zuse_rust_task_command_queue SET origin=$2 WHERE workspace_id=$1 AND message_id='m:run:had'")
            .bind(WS).bind(origin).execute(&f.pool).await.unwrap();
        execute(&f.control, "run:had", reports, f.now).await;
        // The plan is gone: nothing may start the computer again.
        sqlx::query("UPDATE api_cloud_billing_periods SET period_start=period_start+$2,period_end=period_end+$2 WHERE account_id=$1")
            .bind(access().owner_id).bind(10_000_000_000_000_i64).execute(&f.pool).await.unwrap();
        let later = f.now + f.control.max_quiet_awake_ms() + 3_600_000 + 600_000;
        if alive {
            sqlx::query("UPDATE api_cloud_workspaces SET state='ready',runtime_state='online',request_config=jsonb_set(request_config,'{runtimeCredentialExpiresAtMs}',to_jsonb($2::bigint)) WHERE workspace_id=$1")
                .bind(WS).bind(later + 60_000).execute(&f.pool).await.unwrap();
            let mut tx = f.pool.begin().await.unwrap();
            let row: Value = sqlx::query_scalar(
                "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id=$1 FOR UPDATE",
            )
            .bind(WS)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
            let slept = crate::runtime::lifecycle::backstop::force_sleep_tx(
                &mut tx,
                &row,
                1,
                later,
                "rustIdleBackstop",
            )
            .await
            .unwrap()
            .expect(case);
            assert!(slept.alive, "{case}");
            tx.commit().await.unwrap();
        } else {
            // Its runtime never renewed its credential.
            assert!(
                f.control.backstop_sleep_once(later).await.unwrap(),
                "{case}"
            );
        }
        // The pause completes.
        let op: String = sqlx::query_scalar("SELECT operation_id FROM zuse_rust_lifecycle_operations WHERE workspace_id=$1 AND action='pause' ORDER BY created_at DESC LIMIT 1")
            .bind(WS).fetch_one(&f.pool).await.unwrap();
        sleep(&f, &op, "paused").await;
        let mut tx = f.pool.begin().await.unwrap();
        let woke = f
            .control
            .wake_when_paused_tx(&mut tx, WS, &op, later + 1)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        assert!(!woke, "{case}");
        assert_eq!(wakes(&f).await, 0, "{case}");
        assert_eq!(shown(&f, message).await, (state, held), "{case}");
        let kept = stored(&f, message).await;
        assert_eq!(kept["attempt"], attempt, "{case}");
        assert_eq!(
            kept["state"],
            if attempt == 2 { "queued" } else { "claimed" },
            "{case}"
        );
        f.close().await;
    }
}

/// A person removes a waiting message. Its id is spent: sending it again,
/// from this app or a tab that never saw the removal, never runs it.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_removed_message_stays_removed() {
    let f = fixture(&[]).await;
    send(&f, queue("one", "First"), f.now).await.unwrap();
    send(&f, queue("two", "Second"), f.now).await.unwrap();
    let remove = w::Request {
        command_id: "remove".into(),
        session_id: SESSION.into(),
        wake: w::WakePolicy::PreserveSleep,
        action: w::Action::Delete {
            queue_id: "one".into(),
            revision: 1,
            lease_id: None,
        },
    };
    send(&f, remove, f.now + 1).await.unwrap();
    let mut again = queue("one", "First, but better");
    again.command_id = "c:one:again".into();
    let answered = send(&f, again, f.now + 2).await.unwrap();
    assert_eq!(answered["durablyAdmitted"], true);
    assert_eq!(answered["commandId"], "c:one:again");
    assert_eq!(answered["state"], "deleted");
    let kept = record(&f, "one").await;
    assert_eq!(kept.state, w::MessageState::Cancelled);
    assert_eq!(kept.input.text, "First");
    assert_eq!(record(&f, "two").await.state, w::MessageState::Held);
    f.close().await;
}

/// MSG-18: a message that landed is a success, also when the app words the
/// same send differently because the server changed in between.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_message_that_landed_is_not_refused_in_another_shape() {
    let f = idle().await;
    let queued = |text: &str| {
        let mut request = queue("m:run:shape", text);
        request.command_id = "run:shape".into();
        request
    };
    send(&f, run("run:shape", &[]), f.now).await.unwrap();
    for server in ["this", "older"] {
        if server == "older" {
            // What a server from before message rows leaves of a direct send.
            sqlx::query("DELETE FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND message_id='m:run:shape'")
                .bind(WS).execute(&f.pool).await.unwrap();
        }
        let landed = send(&f, queued("read the file"), f.now + 1).await.unwrap();
        assert_eq!(landed["durablyAdmitted"], true, "{server}");
        assert_eq!(landed["state"], "accepted", "{server}");
        assert_eq!(landed["executionCommandId"], "run:shape", "{server}");
        // Other words under the same id are still that message.
        let other = send(&f, queued("something else"), f.now + 1).await.unwrap();
        assert_eq!(other["executionCommandId"], "run:shape", "{server}");
    }
    assert_eq!(count(&f, "SELECT count(*) FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND message_id='m:run:shape'").await, 1);
    f.close().await;
}

/// How many wakes the message has used, and when the next may be asked for.
async fn wake_tries(f: &Fixture, message: &str) -> (i64, Option<i64>) {
    sqlx::query_as("SELECT wake_attempts::bigint,wake_next_at FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND message_id=$2")
        .bind(WS).bind(message).fetch_one(&f.application).await.unwrap()
}

/// I6: a computer that cannot wake is asked again 30 seconds and then 5
/// minutes later, three times for one message. Then the message says that the
/// computer needs attention, and only a new wish starts it again.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_wake_that_fails_is_asked_three_times_then_the_computer_needs_attention() {
    let f = idle().await;
    sleep(&f, "pause", "quiesced").await;
    let accepted = send(&f, queue("m1", "Hello"), f.now).await.unwrap();
    assert_eq!(accepted["wake"]["state"], "held");
    assert_eq!(wake_tries(&f, "m1").await, (1, Some(f.now + 30_000)));
    let asleep = (w::MessageState::Held, Some("computer-asleep".into()));
    assert_eq!(shown(&f, "m1").await, asleep);
    // Not before its time.
    drain(&f, f.now + 1).await;
    assert_eq!(wake_tries(&f, "m1").await.0, 1);
    drain(&f, f.now + 31_000).await;
    assert_eq!(wake_tries(&f, "m1").await, (2, Some(f.now + 331_000)));
    assert_eq!(shown(&f, "m1").await, asleep);
    drain(&f, f.now + 62_000).await;
    assert_eq!(wake_tries(&f, "m1").await.0, 2);
    drain(&f, f.now + 332_000).await;
    assert_eq!(wake_tries(&f, "m1").await.0, 3);
    let attention = (
        w::MessageState::Held,
        Some("computer-needs-attention".into()),
    );
    assert_eq!(shown(&f, "m1").await, attention);
    // It could wake now, but this message has used its three.
    sleep(&f, "pause", "paused").await;
    drain(&f, f.now + 1_000_000).await;
    assert_eq!(wakes(&f).await, 0);
    assert_eq!(wake_tries(&f, "m1").await.0, 3);
    assert_eq!(shown(&f, "m1").await, attention, "still said so");
    // Removed, its id is spent (`a_removed_message_stays_removed`): the draft
    // sent again is a new message, and a new wish.
    let revision = stored(&f, "m1").await["revision"].as_i64().unwrap();
    let remove = w::Request {
        command_id: "remove".into(),
        session_id: SESSION.into(),
        wake: w::WakePolicy::PreserveSleep,
        action: w::Action::Delete {
            queue_id: "m1".into(),
            revision,
            lease_id: None,
        },
    };
    send(&f, remove, f.now + 1_000_001).await.unwrap();
    let again = queue("m2", "Hello again");
    send(&f, again, f.now + 1_000_002).await.unwrap();
    assert_eq!(wakes(&f).await, 1);
    assert_eq!(wake_tries(&f, "m2").await, (1, Some(f.now + 1_030_002)));
    assert_eq!(
        wake_tries(&f, "m1").await.0,
        3,
        "the removed one stays as it was"
    );
    f.close().await;
}

/// I6, model finding 12: a message sealed for its computer is the rule's as
/// much as one that waits in the queue. Its computer did not start: it is
/// asked again after 30 seconds and after 5 minutes, three times in all, and
/// then the message says that the computer needs attention.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_sealed_message_whose_computer_did_not_start_is_woken_three_times_too() {
    let f = idle().await;
    sleep(&f, "pause", "paused").await;
    // Sent at once: sealed together with the wake that started.
    send(&f, run("run:sealed", &[]), f.now).await.unwrap();
    let message = "m:run:sealed";
    assert_eq!(stored(&f, message).await["state"], "claimed");
    assert_eq!(wakes(&f).await, 1);
    assert_eq!(wake_tries(&f, message).await, (1, Some(f.now + 30_000)));
    // The provider could not start it, and it was put back to sleep.
    sleep(&f, "pause", "paused").await;
    drain(&f, f.now + 1).await;
    assert_eq!(wakes(&f).await, 1, "not before its time");
    drain(&f, f.now + 31_000).await;
    assert_eq!(wakes(&f).await, 2);
    assert_eq!(wake_tries(&f, message).await, (2, Some(f.now + 331_000)));
    sleep(&f, "pause", "paused").await;
    drain(&f, f.now + 62_000).await;
    assert_eq!(wakes(&f).await, 2, "not before its time");
    let asleep = (w::MessageState::Held, Some("computer-asleep".into()));
    assert_eq!(shown(&f, message).await, asleep);
    drain(&f, f.now + 332_000).await;
    assert_eq!(wakes(&f).await, 3);
    assert_eq!(stored(&f, message).await["held_reason"], Value::Null);
    sleep(&f, "pause", "paused").await;
    for tick in 1..4 {
        drain(&f, f.now + 332_000 + 400_000 * tick).await;
    }
    assert_eq!(wakes(&f).await, 3, "no fourth");
    assert_eq!(wake_tries(&f, message).await.0, 3);
    assert_eq!(stored(&f, message).await["state"], "claimed");
    assert_eq!(
        stored(&f, message).await["held_reason"],
        "computer-needs-attention"
    );
    let attention = (
        w::MessageState::Held,
        Some("computer-needs-attention".into()),
    );
    assert_eq!(shown(&f, message).await, attention);
    assert_eq!(
        count(
            &f,
            "SELECT count(*) FROM zuse_rust_task_command_drains WHERE workspace_id=$1"
        )
        .await,
        0,
        "nothing left to ask for on a timer"
    );
    f.close().await;
}

/// The first start stopped at its deadline: the provider had no computer to
/// give (`allocation/rejection.rs`). Nothing of the computer exists yet.
async fn first_start_stopped(f: &Fixture) {
    let stopped = json!({"version":1,"operationId":"allocate:release","generation":1,
        "artifactId":"fixture-snapshot","machineName":"machine-release","storageIncarnationId":DISK,
        "rejectedAt":f.now,"createReceiptState":"rejected","reason":"no-computer"});
    sqlx::query("UPDATE api_cloud_workspaces SET state='provisioning',desired_state='ready',runtime_state='offline',status_code='cloud_provider_rejected',provider_sandbox_id=NULL,runtime_credential_hash=NULL,request_config=(request_config-'rustStorageEnrollment'-'runtimeBootstrapReceipt')||$2 WHERE workspace_id=$1")
        .bind(WS).bind(json!({"rustAllocationOperationId":"allocate:release","rustAllocationRejection":stopped}))
        .execute(&f.pool).await.unwrap();
    // Its boot grant ran out long ago.
    sqlx::query("UPDATE zuse_rust_allocations SET phase='creating',machine_id=NULL,boot_expires_at=0 WHERE workspace_id=$1")
        .bind(WS).execute(&f.pool).await.unwrap();
    sqlx::query("INSERT INTO zuse_rust_provider_creates(operation_id,workspace_id,machine_name,outcome,updated_at) VALUES('allocate:release',$1,'machine-release','rejected',$2) ON CONFLICT(operation_id) DO UPDATE SET outcome='rejected'")
        .bind(WS).bind(f.now).execute(&f.pool).await.unwrap();
    sqlx::query("UPDATE zuse_rust_jobs SET state='failed',last_error_code='cloud_provider_rejected',lease_token=NULL,lease_expires_at=NULL WHERE resource_id=$1 AND kind='workspace-allocate'")
        .bind(WS).execute(&f.pool).await.unwrap();
}
/// Whether the first start is being worked on again.
async fn starting(f: &Fixture) -> bool {
    let (job, status, stopped, granted): (String, String, bool, bool) = sqlx::query_as("SELECT j.state,w.status_code,w.request_config ? 'rustAllocationRejection',a.boot_expires_at>0 FROM zuse_rust_jobs j JOIN api_cloud_workspaces w ON w.workspace_id=j.resource_id JOIN zuse_rust_allocations a ON a.workspace_id=w.workspace_id WHERE w.workspace_id=$1 AND j.kind='workspace-allocate'")
        .bind(WS).fetch_one(&f.application).await.unwrap();
    let again = job == "pending";
    assert_eq!(status == "allocating", again, "{status}");
    assert_eq!(stopped, !again);
    assert_eq!(granted, again, "a new computer may connect");
    again
}

/// MSG-59: a chat whose first computer never started is started again by what
/// waits for it, by the same rule as a sleeping one: after 30 seconds and
/// after 5 minutes, three times in all. Then only a new wish starts it.
/// Before, nothing did: the message waited until a person found Retry
/// (production, 2026-12-28: an Intern stopped three such chats and sent each a
/// new message, and none was ever taken).
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_message_starts_a_computer_whose_first_start_stopped() {
    let f = idle().await;
    sqlx::query("UPDATE api_cloud_workspaces SET state='provisioning',desired_state='ready',runtime_state='offline' WHERE workspace_id=$1")
        .bind(WS).execute(&f.pool).await.unwrap();
    // Sent while it was starting.
    send(&f, run("run:first", &[]), f.now).await.unwrap();
    let message = "m:run:first";
    assert_eq!(
        wake_tries(&f, message).await.0,
        0,
        "it was starting already"
    );
    first_start_stopped(&f).await;
    assert!(!starting(&f).await);
    drain(&f, f.now + 31_000).await;
    assert!(starting(&f).await);
    assert_eq!(wake_tries(&f, message).await, (1, Some(f.now + 61_000)));

    // Still no computer to give.
    first_start_stopped(&f).await;
    drain(&f, f.now + 40_000).await;
    assert!(!starting(&f).await, "not before its time");
    drain(&f, f.now + 75_000).await;
    assert!(starting(&f).await);
    assert_eq!(wake_tries(&f, message).await, (2, Some(f.now + 375_000)));
    first_start_stopped(&f).await;
    drain(&f, f.now + 380_000).await;
    assert!(starting(&f).await);
    first_start_stopped(&f).await;
    for tick in 1..4 {
        drain(&f, f.now + 380_000 + 400_000 * tick).await;
    }
    assert!(!starting(&f).await, "no fourth");
    let attention = (
        w::MessageState::Held,
        Some("computer-needs-attention".into()),
    );
    assert_eq!(shown(&f, message).await, attention);

    // A new message is a new wish, answered at once.
    let accepted = send(&f, run("run:again", &[]), f.now + 2_000_000)
        .await
        .unwrap();
    assert_eq!(accepted["wake"]["state"], "restarting");
    assert!(starting(&f).await);
    assert_eq!(wakes(&f).await, 0, "there is no computer to resume");
    f.close().await;
}

/// Model finding 12: a message sealed while its computer was starting gets
/// its wake when that start failed, whoever noticed.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_message_sealed_while_its_computer_started_is_woken_when_the_start_failed() {
    let f = idle().await;
    sqlx::query("UPDATE api_cloud_workspaces SET state='provisioning',desired_state='ready',runtime_state='offline' WHERE workspace_id=$1")
        .bind(WS).execute(&f.pool).await.unwrap();
    send(&f, run("run:early", &[]), f.now).await.unwrap();
    let message = "m:run:early";
    assert_eq!(stored(&f, message).await["state"], "claimed");
    assert_eq!(wakes(&f).await, 0, "it was starting already");
    // The start failed and the computer sleeps again.
    sleep(&f, "pause", "paused").await;
    drain(&f, f.now + 31_000).await;
    assert_eq!(wakes(&f).await, 1);
    assert_eq!(wake_tries(&f, message).await, (1, Some(f.now + 61_000)));
    // It started this time and took the message: nothing is asked again.
    awake(&f).await;
    execute(
        &f.control,
        "run:early",
        &[E::Starting, E::Completed],
        f.now + 40_000,
    )
    .await;
    drain(&f, f.now + 62_000).await;
    assert_eq!(wakes(&f).await, 1);
    assert_eq!(
        count(
            &f,
            "SELECT count(*) FROM zuse_rust_task_command_drains WHERE workspace_id=$1"
        )
        .await,
        0
    );
    f.close().await;
}

/// I6: a wake refused for the plan or credits starts nothing and uses none of
/// the message's wakes. The message says what is needed, and wakes the
/// computer once that is there.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn a_wake_refused_for_the_plan_uses_no_wake_and_says_what_is_needed() {
    let f = idle().await;
    sleep(&f, "pause", "paused").await;
    let shift = |by: i64| {
        sqlx::query("UPDATE api_cloud_billing_periods SET period_start=period_start+$2,period_end=period_end+$2 WHERE account_id=$1")
            .bind(access().owner_id)
            .bind(by)
            .execute(&f.pool)
    };
    let away = 10_000_000_000_000;
    shift(away).await.unwrap();
    let accepted = send(&f, queue("m1", "Hello"), f.now).await.unwrap();
    assert_eq!(accepted["durablyAdmitted"], true);
    assert_eq!(accepted["wake"]["state"], "held");
    let needed = (w::MessageState::Held, Some("plan-or-credits-needed".into()));
    assert_eq!(shown(&f, "m1").await, needed);
    drain(&f, f.now + 31_000).await;
    assert_eq!(wakes(&f).await, 0);
    assert_eq!(wake_tries(&f, "m1").await, (0, None));
    assert_eq!(shown(&f, "m1").await, needed, "still said so");
    shift(-away).await.unwrap();
    drain(&f, f.now + 62_000).await;
    assert_eq!(wakes(&f).await, 1);
    assert_eq!(wake_tries(&f, "m1").await.0, 1);
    f.close().await;
}

/// I6: which sender may start a sleeping computer is decided by who it is,
/// never by what its request asks for. An agent in another conversation may
/// not, whatever it asks; an Intern may start its own worker thread.
#[tokio::test]
#[ignore = "requires explicit isolated localhost PostgreSQL"]
async fn an_intern_wakes_its_own_thread_and_no_other_agent_wakes_anything() {
    let f = idle().await;
    sleep(&f, "pause", "paused").await;
    let me = access();
    let from = |origin: Origin, id: &'static str, wake: w::WakePolicy| {
        let mut request = queue(id, "Hello");
        request.wake = wake;
        f.control
            .task_command_submit_with(WS, &me, request, origin, f.now)
    };
    from(Origin::Thread, "agent", w::WakePolicy::PreserveSleep)
        .await
        .unwrap();
    from(Origin::Thread, "agent-asks", w::WakePolicy::ExplicitResume)
        .await
        .unwrap();
    drain(&f, f.now + 31_000).await;
    assert_eq!(wakes(&f).await, 0);
    assert_eq!(wake_tries(&f, "agent-asks").await, (0, None));
    from(Origin::OwnThread, "intern", w::WakePolicy::PreserveSleep)
        .await
        .unwrap();
    assert_eq!(wakes(&f).await, 1);
    f.close().await;
}
