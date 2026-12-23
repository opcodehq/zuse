//! A person's message to an Intern is always recorded, whatever its computer
//! is doing, and runs once the computer can take it (ZUSE-310):
//!
//! ```text
//! asleep                 ─▶ queued, and the queued message wakes the computer
//! asleep, can't wake yet ─▶ queued; the drain starts that wake later, once
//! just created           ─▶ queued until the computer registers the chat
//! sent before the steer  ─▶ the steer answers "already sent", not a refusal
//! ```
//!
//! Every case runs even when an earlier one fails, so a run on older code
//! lists each broken one.
use super::runtime_outdated::{admitted, computer, enqueued, run};
use super::runtime_updates::{CREDENTIAL, attach_runtime, sha};
use super::send_wake::{enrolled, lifecycle_op, row, wakes};
use super::*;
use futures::FutureExt as _;
use std::panic::AssertUnwindSafe;
use zuse_protocol::{
    cloud_lifecycle, cloud_task_commands as w, session_commands::SessionCommandPayload,
};

struct Env<'a> {
    control: &'a std::sync::Arc<RuntimeControl>,
    owner: &'a PgPool,
    pool: &'a PgPool,
    access: &'a crate::access::Access,
    now: i64,
}

impl Env<'_> {
    async fn send(&self, id: &str, request: w::Request, at: i64) -> Result<Value, ApiError> {
        self.control
            .task_command_submit(id, self.access, request, at)
            .await
    }
    async fn drain(&self, id: &str, at: i64) {
        // Bounded: a drain that keeps finding due work is a loop.
        for _ in 0..8 {
            if !self.control.work_task_drain_for(id, at).await.unwrap() {
                return;
            }
        }
        panic!("{id}: the drain never settles");
    }
    async fn queue_state(&self, id: &str, queue: &str) -> String {
        sqlx::query_scalar(
            "SELECT state FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND queue_id=$2",
        )
        .bind(id)
        .bind(queue)
        .fetch_one(self.pool)
        .await
        .unwrap()
    }
    async fn ran(&self, id: &str, message: &str) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND message_id=$2")
            .bind(id)
            .bind(message)
            .fetch_one(self.pool)
            .await
            .unwrap()
    }
    /// The Intern's computer, asleep after a completed pause.
    async fn asleep(&self, id: &str, phase: &str) {
        let pause = format!("pause:{id}");
        lifecycle_op(self.owner, id, &pause, "pause", phase, self.now).await;
        enrolled(
            self.owner,
            id,
            "paused",
            "paused",
            json!({"rustLifecycleOperation":{"id":pause,"action":"pause","phase":phase}}),
        )
        .await;
    }
}

fn queued(session: &str, cid: &str, wake: w::WakePolicy) -> w::Request {
    w::Request {
        command_id: cid.into(),
        session_id: session.into(),
        action: w::Action::Queue {
            queue_id: cid.into(),
            message_id: format!("{cid}-message"),
            input: w::Input {
                run_selection: None,
                text: "Are you there?".into(),
                attachments: vec![],
                computer_files: vec![],
                file_refs: vec![],
                skill_refs: vec![],
                annotations: vec![],
                as_goal: false,
                source: None,
            },
            hold_for_turn_end: true,
            join_turn: false,
        },
        wake,
    }
}

fn steer(session: &str, cid: &str, queue: &str) -> w::Request {
    w::Request {
        command_id: cid.into(),
        session_id: session.into(),
        action: w::Action::SteerNow {
            queue_id: queue.into(),
            revision: 1,
            based_on: None,
            explicit: false,
        },
        wake: w::WakePolicy::PreserveSleep,
    }
}

/// The desktop queues with "preserve sleep" while it believes the Intern is
/// busy. Its computer fell asleep meanwhile: the message must wake it.
async fn a_queued_message_wakes_a_sleeping_computer(env: &Env<'_>) {
    let id = "intern-queue-asleep";
    env.asleep(id, "paused").await;
    let session = format!("session:{id}");
    let request = queued(&session, "asleep-queue", w::WakePolicy::PreserveSleep);
    let accepted = env.send(id, request.clone(), env.now).await.unwrap();
    assert_eq!(accepted["durablyAdmitted"], true);
    assert_eq!(accepted["wake"]["state"], "waking");
    assert_eq!(row(env.pool, id).await["desired_state"], "ready");
    assert_eq!(wakes(env.pool, id).await.len(), 1);
    // A replay of the same send starts nothing more.
    env.send(id, request, env.now + 1).await.unwrap();
    assert_eq!(wakes(env.pool, id).await.len(), 1);
    // It is handed to the waking computer without another click.
    env.drain(id, env.now + 1).await;
    assert_eq!(env.queue_state(id, "asleep-queue").await, "claimed");
    assert_eq!(env.ran(id, "asleep-queue-message").await, 1);
}

/// A pause that never settled refuses the wake. The message is still kept,
/// and its wake starts once it can: once, however often the drain looks.
async fn a_message_is_kept_when_its_computer_cannot_wake_yet(env: &Env<'_>) {
    let id = "intern-wake-later";
    env.asleep(id, "quiesced").await;
    let mut request = run(id, "wake-later", &[], false);
    request.wake = w::WakePolicy::ExplicitResume;
    let accepted = env.send(id, request.clone(), env.now).await.unwrap();
    assert_eq!(accepted["durablyAdmitted"], true);
    assert_eq!(accepted["state"], "queued");
    assert_eq!(accepted["waitingFor"], w::QUEUE_COMPUTER_ASLEEP);
    assert_eq!(accepted["wake"]["state"], "held");
    assert_eq!(
        accepted["wake"]["reason"],
        "cloud_lifecycle_quiescence_required"
    );
    assert!(admitted(env.pool, id, "wake-later").await);
    // Slack sends the same way, as a queued message that asks to wake.
    let session = format!("session:{id}");
    let slack = queued(&session, "wake-later-2", w::WakePolicy::ExplicitResume);
    assert_eq!(
        env.send(id, slack, env.now).await.unwrap()["wake"]["state"],
        "held"
    );
    env.drain(id, env.now + 1).await;
    assert!(wakes(env.pool, id).await.is_empty());
    assert_eq!(row(env.pool, id).await["desired_state"], "paused");
    // The pause settles; the next attempt wakes the computer for them.
    sqlx::query("UPDATE zuse_rust_lifecycle_operations SET phase='paused' WHERE workspace_id=$1")
        .bind(id)
        .execute(env.owner)
        .await
        .unwrap();
    env.drain(id, env.now + 60_000).await;
    assert_eq!(wakes(env.pool, id).await.len(), 1);
    assert_eq!(env.ran(id, "wake-later-message").await, 1);
    // Paused again with the second message still queued: it has used two of
    // its wakes, and its third is not due yet.
    sqlx::query("UPDATE zuse_rust_lifecycle_operations SET phase='ready' WHERE workspace_id=$1")
        .bind(id)
        .execute(env.owner)
        .await
        .unwrap();
    env.asleep_again(id).await;
    env.drain(id, env.now + 120_000).await;
    assert_eq!(wakes(env.pool, id).await.len(), 1, "not before it is due");
    assert_eq!(row(env.pool, id).await["desired_state"], "paused");
}

impl Env<'_> {
    async fn asleep_again(&self, id: &str) {
        let pause = format!("pause-again:{id}");
        lifecycle_op(self.owner, id, &pause, "pause", "paused", self.now + 90_000).await;
        enrolled(
            self.owner,
            id,
            "paused",
            "paused",
            json!({"rustLifecycleOperation":{"id":pause,"action":"pause","phase":"paused"}}),
        )
        .await;
    }
}

/// An interrupted message never holds the ones after it, also one an older
/// server left for a person to review.
async fn a_message_after_an_interrupted_one_wakes_the_computer(env: &Env<'_>) {
    let id = "intern-queue-review";
    env.asleep(id, "paused").await;
    sqlx::query("UPDATE zuse_rust_task_command_execution SET state='outcome-unknown',unknown_reviewed=false WHERE workspace_id=$1")
        .bind(id)
        .execute(env.owner)
        .await
        .unwrap();
    let session = format!("session:{id}");
    let request = queued(&session, "review-queue", w::WakePolicy::PreserveSleep);
    let accepted = env.send(id, request, env.now).await.unwrap();
    assert_eq!(accepted["durablyAdmitted"], true);
    assert_eq!(wakes(env.pool, id).await.len(), 1);
    env.drain(id, env.now + 1).await;
    assert_eq!(env.queue_state(id, "review-queue").await, "claimed");
}

/// Another agent's queued message still waits for the computer's next wake.
async fn an_agents_message_does_not_wake_the_computer(env: &Env<'_>) {
    let id = "intern-queue-agent";
    env.asleep(id, "paused").await;
    let session = format!("session:{id}");
    let request = queued(&session, "agent-queue", w::WakePolicy::PreserveSleep);
    env.control
        .task_command_submit_with(
            id,
            env.access,
            request,
            crate::runtime::messages::Origin::Thread,
            env.now,
        )
        .await
        .unwrap();
    env.drain(id, env.now + 1).await;
    assert_eq!(env.queue_state(id, "agent-queue").await, "queued");
    assert!(wakes(env.pool, id).await.is_empty());
}

/// The Intern asked for that work: its worker thread's report starts the
/// Intern's sleeping computer, by the same rule as a person's message.
async fn a_worker_threads_report_wakes_its_interns_computer(env: &Env<'_>) {
    let id = "intern-queue-report";
    env.asleep(id, "paused").await;
    let session = format!("session:{id}");
    let request = queued(&session, "report-queue", w::WakePolicy::PreserveSleep);
    env.control
        .task_command_submit_with(
            id,
            env.access,
            request,
            crate::runtime::messages::Origin::Report,
            env.now,
        )
        .await
        .unwrap();
    assert_eq!(wakes(env.pool, id).await.len(), 1);
}

/// Capacity comes first: without it no computer starts. The message is kept
/// whatever its request asks for, says what is needed, and has used none of
/// its wakes.
async fn a_send_without_capacity_starts_no_computer(env: &Env<'_>) {
    let id = "intern-no-capacity";
    env.asleep(id, "paused").await;
    let shift = |by: i64| {
        sqlx::query("UPDATE api_cloud_billing_periods SET period_start=period_start+$2,period_end=period_end+$2 WHERE account_id=$1")
            .bind(env.access.owner_id.clone())
            .bind(by)
            .execute(env.owner)
    };
    let away = 10_000_000_000_000;
    shift(away).await.unwrap();
    let session = format!("session:{id}");
    let explicit = env
        .send(
            id,
            queued(&session, "broke-explicit", w::WakePolicy::ExplicitResume),
            env.now,
        )
        .await;
    let implicit = env
        .send(
            id,
            queued(&session, "broke-queue", w::WakePolicy::PreserveSleep),
            env.now,
        )
        .await;
    let woke = wakes(env.pool, id).await;
    shift(-away).await.unwrap();
    assert_eq!(explicit.unwrap()["wake"]["state"], "held");
    assert!(admitted(env.pool, id, "broke-explicit").await);
    assert_eq!(implicit.unwrap()["wake"]["state"], "held");
    assert!(woke.is_empty());
    let held: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT held_reason FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND wake_attempts=0 ORDER BY position",
    )
    .bind(id)
    .fetch_all(env.pool)
    .await
    .unwrap();
    assert_eq!(
        held,
        [Some("cloud_billing_period_missing".to_owned()), None],
        "the first that waits says why"
    );
    // Capacity is back: the kept messages start a wake at once.
    env.drain(id, env.now + 60_000).await;
    assert_eq!(wakes(env.pool, id).await.len(), 1);
}

/// The drain sends the queued message before the app's "send now" arrives.
async fn a_steer_on_a_message_already_sent_is_answered(env: &Env<'_>) {
    let id = "intern-steer-late";
    env.asleep(id, "paused").await;
    let session = format!("session:{id}");
    let request = queued(&session, "late-steer", w::WakePolicy::ExplicitResume);
    env.send(id, request, env.now).await.unwrap();
    env.drain(id, env.now + 1).await;
    let answered = env
        .send(
            id,
            steer(&session, "steer-click", "late-steer"),
            env.now + 2,
        )
        .await
        .unwrap();
    assert_eq!(answered["durablyAdmitted"], true);
    assert_eq!(answered["state"], "claimed");
    assert_eq!(answered["messageId"], "late-steer-message");
    assert_eq!(env.ran(id, "late-steer-message").await, 1, "sent once");
    // A removed message is still gone.
    let request = queued(&session, "removed", w::WakePolicy::PreserveSleep);
    env.send(id, request, env.now + 3).await.unwrap();
    let mut delete = steer(&session, "remove-click", "removed");
    delete.action = w::Action::Delete {
        queue_id: "removed".into(),
        revision: 1,
        lease_id: None,
    };
    env.send(id, delete, env.now + 4).await.unwrap();
    let refused = env
        .send(id, steer(&session, "steer-removed", "removed"), env.now + 5)
        .await
        .unwrap_err();
    assert_eq!(refused.code, "cloud_task_queue_already_claimed");
}

/// The app opens and writes to a new Intern's conversation before its
/// computer registered it. Nothing is refused, nothing reaches the computer
/// early, and the message then carries the start the computer gave it.
async fn a_new_intern_takes_messages_before_its_computer_is_up(env: &Env<'_>) {
    let id = "intern-new";
    enrolled(
        env.owner,
        id,
        "provisioning",
        "ready",
        json!({
            "computerPurpose": zuse_protocol::interns::COMPUTER_PURPOSE,
            "zapperLaunch": {"zapperId": "scout"},
            "runtimeSigningKeyThumbprint":"signing",
        }),
    )
    .await;
    attach_runtime(env.owner, id, &sha('a'), env.now).await;
    let session = zuse_protocol::interns::first_coordinator_chat("scout");
    let page = env
        .control
        .task_command_queue(id, env.access, &session)
        .await
        .unwrap();
    assert_eq!(page["items"], json!([]));
    let before = enqueued(env.pool, id).await;
    let mut first = run(id, "new-first", &[], false);
    first.session_id = session.clone();
    first.wake = w::WakePolicy::ExplicitResume;
    let accepted = env.send(id, first, env.now + 5_000).await.unwrap();
    assert_eq!(accepted["durablyAdmitted"], true);
    assert_eq!(accepted["state"], "queued");
    assert_eq!(accepted["queuedItemId"], "new-first-message");
    let second = queued(&session, "new-second", w::WakePolicy::PreserveSleep);
    env.send(id, second, env.now + 5_001).await.unwrap();
    // "Send now" is accepted too and leaves it queued.
    let click = env
        .send(
            id,
            steer(&session, "new-steer", "new-second"),
            env.now + 5_002,
        )
        .await
        .unwrap();
    assert_eq!(click["state"], "queued");
    env.drain(id, env.now + 5_003).await;
    assert_eq!(
        enqueued(env.pool, id).await,
        before,
        "held for the computer"
    );
    let page = env
        .control
        .task_command_queue(id, env.access, &session)
        .await
        .unwrap();
    assert_eq!(page["items"].as_array().unwrap().len(), 2);
    // Any other unknown conversation is still refused.
    let stranger = queued("zapper-other-0", "stranger", w::WakePolicy::PreserveSleep);
    assert_eq!(
        env.send(id, stranger, env.now + 5_004)
            .await
            .unwrap_err()
            .code,
        "cloud_task_session_not_registered"
    );
    // The computer registers it, with a start before the message.
    let started = env.now + 1_234;
    env.control
        .runtime_register_sessions(
            id,
            CREDENTIAL,
            &[(session.clone(), Some(started))],
            env.now + 56_000,
        )
        .await
        .unwrap();
    env.drain(id, env.now + 56_001).await;
    assert_eq!(env.queue_state(id, "new-first-message").await, "claimed");
    let command: String = sqlx::query_scalar("SELECT claimed_command_id FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND queue_id='new-first-message'")
        .bind(id)
        .fetch_one(env.pool)
        .await
        .unwrap();
    let native = super::interrupts::native(env.control, env.pool, id, &command).await;
    assert!(matches!(native.payload, SessionCommandPayload::Run { .. }));
    // A different start is refused by the computer as another conversation.
    assert_eq!(
        native.runtime_binding.unwrap().session.unwrap().created_at,
        started
    );
}

/// Its computer went to sleep before it registered the conversation, and could
/// not wake when the first message came.
async fn a_new_intern_asleep_wakes_once_it_can(env: &Env<'_>) {
    let id = "intern-new-asleep";
    env.asleep(id, "quiesced").await;
    enrolled(
        env.owner,
        id,
        "paused",
        "paused",
        json!({
            "computerPurpose": zuse_protocol::interns::COMPUTER_PURPOSE,
            "zapperLaunch": {"zapperId": "sleeper"},
        }),
    )
    .await;
    let session = zuse_protocol::interns::first_coordinator_chat("sleeper");
    let first = queued(&session, "asleep-first", w::WakePolicy::PreserveSleep);
    let accepted = env.send(id, first, env.now).await.unwrap();
    assert_eq!(accepted["wake"]["state"], "held");
    env.drain(id, env.now + 1).await;
    assert!(wakes(env.pool, id).await.is_empty());
    sqlx::query("UPDATE zuse_rust_lifecycle_operations SET phase='paused' WHERE workspace_id=$1")
        .bind(id)
        .execute(env.owner)
        .await
        .unwrap();
    env.drain(id, env.now + 60_000).await;
    assert_eq!(wakes(env.pool, id).await.len(), 1);
    assert_eq!(env.queue_state(id, "asleep-first").await, "queued");
}

/// A new Intern's computer went to sleep before it registered the
/// conversation, and its first wake failed. It is woken again 30 seconds and
/// then 5 minutes later; after three it stays asleep and says that it needs
/// attention.
async fn a_new_intern_whose_wake_fails_is_woken_again_at_most_three_times(env: &Env<'_>) {
    let id = "intern-new-wakes";
    env.asleep(id, "quiesced").await;
    enrolled(
        env.owner,
        id,
        "paused",
        "paused",
        json!({
            "computerPurpose": zuse_protocol::interns::COMPUTER_PURPOSE,
            "zapperLaunch": {"zapperId": "napper"},
        }),
    )
    .await;
    let session = zuse_protocol::interns::first_coordinator_chat("napper");
    let first = queued(&session, "napper-first", w::WakePolicy::PreserveSleep);
    let accepted = env.send(id, first, env.now).await.unwrap();
    assert_eq!(accepted["wake"]["state"], "held");
    sqlx::query("UPDATE zuse_rust_lifecycle_operations SET phase='paused' WHERE workspace_id=$1")
        .bind(id)
        .execute(env.owner)
        .await
        .unwrap();
    // It can wake now; it is asked again 30 seconds after the first time.
    env.drain(id, env.now + 1).await;
    assert!(wakes(env.pool, id).await.is_empty());
    env.drain(id, env.now + 31_000).await;
    assert_eq!(wakes(env.pool, id).await.len(), 1);
    // It fell asleep again before it took the message: once more, 5 minutes
    // after that.
    env.asleep_as(id, "again-1").await;
    env.drain(id, env.now + 62_000).await;
    assert_eq!(wakes(env.pool, id).await.len(), 1);
    env.drain(id, env.now + 332_000).await;
    assert_eq!(wakes(env.pool, id).await.len(), 2);
    // And again: the message has used its three.
    env.asleep_as(id, "again-2").await;
    env.drain(id, env.now + 1_000_000).await;
    env.drain(id, env.now + 2_000_000).await;
    assert_eq!(wakes(env.pool, id).await.len(), 2);
    assert_eq!(env.queue_state(id, "napper-first").await, "queued");
    let held: Option<String> = sqlx::query_scalar(
        "SELECT held_reason FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND queue_id='napper-first'",
    )
    .bind(id)
    .fetch_one(env.pool)
    .await
    .unwrap();
    assert_eq!(
        held.as_deref(),
        Some("cloud_lifecycle_transition_unavailable")
    );
}

impl Env<'_> {
    /// Asleep once more, after pause `op` completed.
    async fn asleep_as(&self, id: &str, op: &str) {
        let pause = format!("pause-{op}:{id}");
        lifecycle_op(self.owner, id, &pause, "pause", "paused", self.now).await;
        enrolled(
            self.owner,
            id,
            "paused",
            "paused",
            json!({"rustLifecycleOperation":{"id":pause,"action":"pause","phase":"paused"}}),
        )
        .await;
    }
}

pub(super) async fn exercise(
    control: &std::sync::Arc<RuntimeControl>,
    owner: &PgPool,
    pool: &PgPool,
    access: &crate::access::Access,
    master: &crate::crypto::MasterKey,
    plan: impl Fn(&str) -> Value,
    now: i64,
) {
    let caps = vec![
        json!("rust-rpc-v1"),
        json!("rust-session-commands-v1"),
        json!(w::CAPABILITY),
        json!(w::DIRECT_UPLOADS_CAPABILITY),
        json!(w::MESSAGE_ACCESS_MODE_CAPABILITY),
        json!(cloud_lifecycle::CAPABILITY),
    ];
    for id in [
        "intern-queue-asleep",
        "intern-wake-later",
        "intern-queue-review",
        "intern-queue-agent",
        "intern-queue-report",
        "intern-no-capacity",
        "intern-steer-late",
        "intern-new",
        "intern-new-asleep",
        "intern-new-wakes",
    ] {
        computer(
            control,
            pool,
            access,
            master,
            plan(id),
            Some(caps.clone()),
            now,
        )
        .await;
    }
    let env = Env {
        control,
        owner,
        pool,
        access,
        now,
    };
    let mut failed = vec![];
    macro_rules! case {
        ($name:ident) => {
            let outcome = AssertUnwindSafe($name(&env)).catch_unwind().await;
            println!(
                "intern_sends::{} ... {}",
                stringify!($name),
                if outcome.is_ok() { "ok" } else { "FAILED" }
            );
            if outcome.is_err() {
                failed.push(stringify!($name));
            }
        };
    }
    case!(a_queued_message_wakes_a_sleeping_computer);
    case!(a_message_is_kept_when_its_computer_cannot_wake_yet);
    case!(a_message_after_an_interrupted_one_wakes_the_computer);
    case!(an_agents_message_does_not_wake_the_computer);
    case!(a_worker_threads_report_wakes_its_interns_computer);
    case!(a_send_without_capacity_starts_no_computer);
    case!(a_steer_on_a_message_already_sent_is_answered);
    case!(a_new_intern_takes_messages_before_its_computer_is_up);
    case!(a_new_intern_asleep_wakes_once_it_can);
    case!(a_new_intern_whose_wake_fails_is_woken_again_at_most_three_times);
    assert!(failed.is_empty(), "{failed:?}");
}
