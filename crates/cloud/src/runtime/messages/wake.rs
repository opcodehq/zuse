//! The one rule that starts a computer for a message (invariant I6).
//!
//! ```text
//! wake wanted  <=>  a message has not started
//!                   and its origin may wake            (ORIGINS)
//!                   and its computer is down           (down)
//!                   and it has used fewer than 3 wakes (wake_attempts)
//!                   and its next wake is due           (wake_next_at)
//! ```
//!
//! [`RuntimeControl::evaluate_tx`] reads those facts and has one effect: the
//! lifecycle's `task_command_wake_tx`, which checks the plan and credits
//! before it starts anything. It is asked whenever a fact may have changed (a
//! message was accepted or acted on, a pause completed, the drain looks at a
//! waiting message again) and what it does depends only on the rows, never on
//! who asked. Nothing else starts a computer for a message
//! (`writers_lint.rs`).
//!
//! A message an older server left standing long ago wants nothing any more
//! (`task_commands/leftovers.rs`).
//!
//! A message that has not started is one that waits in the queue (not paused
//! by a person, not being edited, not moving away), or one sealed for its
//! computer that the computer has not begun: sealed with a wake that started
//! (`accept.rs` seals and evaluates in one savepoint), or while the computer
//! was starting or awake. Both are the rule's in the same way: the same three
//! wakes, the same times between them, the same origins. The drain's timer
//! asks for both: a conversation with a sealed message is looked at again
//! (`watch_sealed_tx`, `promote.rs`) until its computer has the message or
//! the message has used its wakes.
use super::*;
use crate::runtime::task_commands::leftovers::TOO_OLD_MS;
use axum::http::StatusCode;
use zuse_protocol::{cloud_handoff, cloud_task_commands::QUEUE_COMPUTER_ASLEEP};

/// Wakes one message may start or try.
const ATTEMPTS: i64 = 3;
/// How long after its first wake a message may ask again, and after any other.
const SOON_MS: i64 = 30_000;
const LATER_MS: i64 = 300_000;
/// A wake that could not start, as it is stored when the lifecycle's own code
/// is not one a message can wait with.
const UNAVAILABLE: &str = "cloud_lifecycle_transition_unavailable";
/// A refusal for the plan whose code nobody listed in `held.rs`.
const NO_PLAN: &str = "cloud_entitlement_required";

/// A queue row `q` whose attempt is sealed and its computer has not begun it.
pub(in crate::runtime) const SEALED: &str = "q.state='claimed' AND EXISTS(SELECT 1 FROM zuse_rust_task_command_execution e WHERE e.workspace_id=q.workspace_id AND e.command_id=q.claimed_command_id AND e.state='queued')";

/// Which origins may start a sleeping computer. An agent in another
/// conversation never does; an Intern starts its own worker thread. A turn a
/// computer started itself ran on a computer that was awake.
const ORIGINS: [(Origin, bool); 9] = [
    (Origin::App, true),
    (Origin::Chat, true),
    (Origin::Launch, true),
    (Origin::OwnThread, true),
    (Origin::Report, true),
    (Origin::Automation, true),
    (Origin::PullRequest, true),
    (Origin::Thread, false),
    (Origin::SelfStarted, false),
];

pub(in crate::runtime) fn may_wake(origin: Origin) -> bool {
    ORIGINS
        .iter()
        .any(|(listed, wakes)| *listed == origin && *wakes)
}
/// The same for a stored origin. A message from before origins were stored
/// came from an app.
fn stored_may_wake(origin: Option<&str>) -> bool {
    origin.is_none_or(|name| {
        ORIGINS
            .iter()
            .any(|(listed, wakes)| listed.as_str() == name && *wakes)
    })
}

/// Whether `action` is one an archived computer is brought back for: a
/// message, sending or retrying one that waits, or an answer.
pub(in crate::runtime) fn needs_computer(action: &wire::Action) -> bool {
    use zuse_protocol::session_commands::SessionCommandPayload as Payload;
    is_message(action)
        || matches!(
            action,
            wire::Action::SendNow { .. }
                | wire::Action::Retry { .. }
                | wire::Action::Submit {
                    payload: Payload::RespondInput { .. },
                    ..
                }
        )
}

/// What one evaluation did. Routes word it for their senders.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::runtime) enum Wake {
    /// No message wants this computer started.
    NotWanted,
    /// Messages want it, and none may ask again yet.
    Later,
    /// The computer is on its way already: a pause in flight ends first. The
    /// lifecycle's own words.
    Underway(Value),
    /// A wake or a restart of a failed setup started. The lifecycle's words.
    Started(Value),
    /// The wake could not start. Counted, and asked for again.
    Failed(&'static str),
    /// The wake could not start and no message has a wake left, or all had
    /// used theirs before.
    GaveUp(&'static str),
    /// No plan, credits or access. Nothing was tried and nothing counted.
    Refused(&'static str),
}
impl Wake {
    pub(in crate::runtime) fn started(&self) -> bool {
        matches!(self, Self::Started(_))
    }
    /// Whether messages want the computer and it stays asleep for now.
    pub(in crate::runtime) fn kept_asleep(&self) -> bool {
        matches!(
            self,
            Self::Later | Self::Failed(_) | Self::GaveUp(_) | Self::Refused(_)
        )
    }
    /// The code (`held.rs`) the waiting messages are held with.
    pub(in crate::runtime) fn held(&self) -> Option<&'static str> {
        match self {
            Self::NotWanted | Self::Underway(_) | Self::Started(_) => None,
            Self::Later | Self::Failed(_) => Some(QUEUE_COMPUTER_ASLEEP),
            Self::GaveUp(_) => Some(held::WAKES_USED),
            Self::Refused(code) => Some(code),
        }
    }
    /// Whether the rule is asked again on a timer for a sealed message of
    /// `row`'s computer: not once every message used its wakes, and not while
    /// nothing wants a computer that sleeps or runs.
    pub(in crate::runtime) fn again(&self, row: &Value) -> bool {
        match self {
            Self::GaveUp(_) => false,
            Self::NotWanted => between(row),
            _ => true,
        }
    }
    /// `wake` in an acceptance, as released apps have always been sent it.
    pub(in crate::runtime) fn reply(&self) -> Option<Value> {
        match self {
            Self::NotWanted | Self::Later => None,
            Self::Underway(wake) | Self::Started(wake) => Some(wake.clone()),
            Self::Failed(code) | Self::GaveUp(code) | Self::Refused(code) => {
                Some(json!({"state":"held","reason":code}))
            }
        }
    }
}

/// Whether the computer is down in a way a wake ends: asleep, falling asleep,
/// or stopped in a setup that only failed to reach the network. One that
/// needs attention, is being recreated or restarted, is starting, or is
/// deleted or archived is not woken by a message.
fn down(row: &Value) -> bool {
    if held::computer(row).is_some() {
        return false;
    }
    let state = row["state"].as_str();
    match row["desired_state"].as_str() {
        Some("paused") => matches!(state, Some("paused" | "pausing")),
        Some("ready") => state == Some("setup") && RuntimeControl::setup_network_failure(row),
        _ => false,
    }
}

/// Neither down nor running: on its way to one of them, and it may not arrive.
fn between(row: &Value) -> bool {
    !down(row) && !(row["state"] == "ready" && row["desired_state"] == "ready")
}

/// A message that has not started and may wake its computer.
struct Wanting {
    session: String,
    message: String,
    actor: String,
    /// It waits in the queue; otherwise it is sealed.
    queued: bool,
    attempts: i64,
    next_at: Option<i64>,
}
impl Wanting {
    fn due(&self, now: i64) -> bool {
        self.attempts < ATTEMPTS && self.next_at.is_none_or(|at| at <= now)
    }
}

/// What a wake that was tried is in the timeline of a message that was due
/// for it: started, failed, or failed with no wake left for this message.
fn tried(wake: &Wake, message: &Wanting) -> Option<(trace::Event, Option<&'static str>)> {
    match wake {
        Wake::Started(_) => Some((trace::Event::WakeStarted, None)),
        Wake::Failed(code) | Wake::GaveUp(code) if message.attempts + 1 >= ATTEMPTS => {
            Some((trace::Event::WakeExhausted, Some(*code)))
        }
        Wake::Failed(code) | Wake::GaveUp(code) => Some((trace::Event::WakeFailed, Some(*code))),
        _ => None,
    }
}

async fn wanting_tx(
    tx: &mut Transaction<'_, Postgres>,
    workspace: &str,
    now: i64,
) -> Result<Vec<Wanting>, ApiError> {
    type Stored = (
        String,
        String,
        String,
        Option<String>,
        Option<String>,
        bool,
        i64,
        Option<i64>,
    );
    let stored: Vec<Stored> = sqlx::query_as(&format!("SELECT q.session_id,q.message_id,q.actor_id,q.origin,q.held_reason,q.state='queued',q.wake_attempts::bigint,q.wake_next_at FROM zuse_rust_task_command_queue q WHERE q.workspace_id=$1 AND ((q.state='queued' AND q.edit_lease_hash IS NULL AND (q.origin IS NOT NULL OR q.created_at>=$2 OR q.attempt>1)) OR ({SEALED} AND (q.origin IS NOT NULL OR EXISTS(SELECT 1 FROM zuse_rust_task_command_execution e WHERE e.workspace_id=q.workspace_id AND e.command_id=q.claimed_command_id AND e.created_at>=$2)))) ORDER BY q.position,q.queue_id"))
        .bind(workspace).bind(now - TOO_OLD_MS).fetch_all(&mut **tx).await?;
    let mut wanting: Vec<Wanting> = stored
        .into_iter()
        .filter(|(_, _, _, origin, held, ..)| {
            stored_may_wake(origin.as_deref())
                && !matches!(
                    held.as_deref(),
                    Some(cloud_handoff::IN_PROGRESS | cloud_handoff::CHAT_MOVED)
                )
        })
        .map(
            |(session, message, actor, _, _, queued, attempts, next_at)| Wanting {
                session,
                message,
                actor,
                queued,
                attempts,
                next_at,
            },
        )
        .collect();
    if wanting.is_empty() {
        return Ok(wanting);
    }
    // A queue a person paused sends nothing when its computer wakes. What was
    // sealed is past the queue: only a conversation that ended stops it.
    let sessions: Vec<&str> = wanting.iter().map(|m| m.session.as_str()).collect();
    let stopped: Vec<(String, bool)> = sqlx::query_as("SELECT session_id,state<>'active' FROM zuse_rust_task_command_sessions WHERE workspace_id=$1 AND session_id=ANY($2) AND (queue_paused OR state<>'active')")
        .bind(workspace).bind(&sessions).fetch_all(&mut **tx).await?;
    wanting.retain(|m| {
        !stopped
            .iter()
            .any(|(session, ended)| *session == m.session && (*ended || m.queued))
    });
    Ok(wanting)
}

impl RuntimeControl {
    /// Start `row`'s computer when a message wants it (the module's rule), and
    /// say what happened. Callers hold the workspace lock and pass the row as
    /// they locked it. A wake that starts or fails uses one wake of every
    /// message that was due; a refusal for the plan uses none. Messages left
    /// waiting are held with the reason. An error is the database's only: a
    /// wake that can't start is an answer, not an error.
    pub(in crate::runtime) async fn evaluate_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        now: i64,
    ) -> Result<Wake, ApiError> {
        // Only a computer the server keeps messages for has any that wait.
        if !super::super::task_commands::command_mode(row) {
            return Ok(Wake::NotWanted);
        }
        let id = required(row, "workspace_id")?;
        if !down(row) {
            // A computer on its way up may not get there: what is sealed for
            // it is looked at again.
            if between(row) {
                Self::watch_sealed_tx(tx, id, now + SOON_MS).await?;
            }
            return Ok(Wake::NotWanted);
        }
        let wanting = wanting_tx(tx, id, now).await?;
        if wanting.is_empty() {
            return Ok(Wake::NotWanted);
        }
        let due: Vec<&Wanting> = wanting.iter().filter(|m| m.due(now)).collect();
        let wake = if due.is_empty() {
            if wanting.iter().all(|m| m.attempts >= ATTEMPTS) {
                Wake::GaveUp(UNAVAILABLE)
            } else {
                Wake::Later
            }
        } else {
            self.wake_once_tx(tx, row, &due, now).await?
        };
        if let Some(code) = wake.held() {
            let mut sessions: Vec<&str> = wanting
                .iter()
                .filter(|m| m.queued)
                .map(|m| m.session.as_str())
                .collect();
            sessions.sort_unstable();
            sessions.dedup();
            for session in sessions {
                transitions::hold_first_tx(&mut **tx, id, session, Some(code), now).await?;
            }
        }
        let mut sealed = false;
        for message in wanting.iter().filter(|m| !m.queued) {
            sealed = true;
            let (session, message) = (&message.session, &message.message);
            transitions::hold_sealed_tx(&mut **tx, id, session, message, wake.held(), now).await?;
        }
        if sealed && wake.again(row) {
            Self::watch_sealed_tx(tx, id, now + SOON_MS).await?;
        }
        // After the hold, so a message out of wakes reads as that last.
        for message in &due {
            if let Some((event, code)) = tried(&wake, message) {
                let of = trace::Of::Message {
                    session: &message.session,
                    message: &message.message,
                };
                trace::note_tx(&mut **tx, id, of, event, code, now).await;
            }
        }
        Ok(wake)
    }

    /// The effect, in a savepoint: a wake that can't start leaves nothing of
    /// itself behind and the transaction usable.
    async fn wake_once_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        due: &[&Wanting],
        now: i64,
    ) -> Result<Wake, ApiError> {
        let id = required(row, "workspace_id")?;
        let first = due[0];
        let attempt = first.attempts + 1;
        // The lifecycle keeps one operation for each key.
        let key = format!("{}:{}:{attempt}:{now}", first.session, first.message);
        let result = {
            let mut savepoint = sqlx::Acquire::begin(&mut **tx).await?;
            let result = self
                .task_command_wake_tx(&mut savepoint, row, &first.actor, &key, now)
                .await;
            match result {
                Ok(_) => savepoint.commit().await?,
                Err(_) => savepoint.rollback().await?,
            }
            result
        };
        let tried = match result {
            Ok(wake) => {
                if !matches!(wake["state"].as_str(), Some("waking" | "restarting")) {
                    return Ok(Wake::Underway(wake));
                }
                Wake::Started(wake)
            }
            Err(refused) => {
                let code = refused.code;
                if refused.status == StatusCode::FORBIDDEN || held::needs_a_person(code) {
                    tracing::info!(workspace = %id, session = %first.session, message_id = %first.message, code, event = "held", "Message waits: no plan, credits or access to start its computer");
                    return Ok(Wake::Refused(if held::listed(code) {
                        code
                    } else {
                        NO_PLAN
                    }));
                }
                let last = due.iter().all(|m| m.attempts + 1 >= ATTEMPTS);
                let code = if held::wake_failed(code) {
                    code
                } else {
                    UNAVAILABLE
                };
                if last {
                    Wake::GaveUp(code)
                } else {
                    Wake::Failed(code)
                }
            }
        };
        let (sessions, messages): (Vec<String>, Vec<String>) = due
            .iter()
            .map(|m| (m.session.clone(), m.message.clone()))
            .unzip();
        transitions::wake_tried_tx(
            &mut **tx,
            id,
            &sessions,
            &messages,
            now + SOON_MS,
            now + LATER_MS,
        )
        .await?;
        Ok(tried)
    }

    /// An answer to a question resumes the turn that asked it. It is not a
    /// message, so not the rule's: its computer wakes for it at once, and when
    /// that can't be done the answer is not taken either. `None` when the
    /// computer is not down, or the sender may not wake it.
    pub(in crate::runtime) async fn wake_for_answer_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        actor: &str,
        command: &str,
        origin: Origin,
        now: i64,
    ) -> Result<Option<Value>, ApiError> {
        if !may_wake(origin) || !down(row) {
            return Ok(None);
        }
        self.task_command_wake_tx(tx, row, actor, command, now)
            .await
            .map(Some)
    }

    /// An automation of the computer `id` is due. It is an event the computer
    /// fetches itself and not a message, so not the rule's; its worker retries.
    ///
    /// Nobody is asking, so there is no member to check here. A workspace's
    /// computer acts as the member it was created for, and the lifecycle
    /// worker checks that they still belong before a machine starts
    /// (`worker_scope.rs`). The automation worker cannot look members up.
    ///
    /// A computer whose machine was removed after its backup has nothing to
    /// wake. It is restored, and a restore that failed is started again, as
    /// Resume does: its row says "provisioning" either way, which the
    /// lifecycle's wake takes for a computer on its way up.
    pub(in crate::runtime) async fn wake_for_automation(
        &self,
        id: &str,
        owner: &str,
        command: &str,
        now: i64,
    ) -> Result<(), ApiError> {
        self.require_workspace_plan(owner, now).await?;
        let mut tx = self.pool.begin().await?;
        // A restore moves the owner row to a new generation, so that row is
        // locked for it first, before the workspace's.
        let (row, _, _) = lifecycle::locking::workspace(&mut tx, id, true).await?;
        if row["account_id"] != owner {
            return Err(ApiError::not_found("cloud_workspace_not_found"));
        }
        // A recreation restores its computer itself.
        if recreation::leases_blocked(&row) {
            return Err(ApiError::conflict("computer_recreation_in_progress"));
        }
        let resume = zuse_protocol::cloud_lifecycle::Action::Resume;
        if self
            .recovery_action(&mut tx, &row, resume, command, now)
            .await?
        {
            tx.commit().await?;
            return Ok(());
        }
        let chat = crate::access::WorkspaceChat::from_row(&row)?;
        let actor = match chat.scope() {
            crate::access::Scope::Personal => owner,
            crate::access::Scope::Organization { .. } => chat.runtime_actor()?,
        };
        self.task_command_wake_tx(&mut tx, &row, actor, command, now)
            .await?;
        tx.commit().await?;
        crate::runtime::lifecycle::wakeup::send();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_origin_is_in_the_table_once_and_only_another_agent_never_wakes() {
        // A new origin does not compile here until it is given a row.
        let row = |origin: Origin| match origin {
            Origin::App
            | Origin::Chat
            | Origin::Thread
            | Origin::OwnThread
            | Origin::Report
            | Origin::PullRequest
            | Origin::Launch
            | Origin::Automation
            | Origin::SelfStarted => ORIGINS.iter().filter(|(o, _)| *o == origin).count(),
        };
        for (origin, wakes) in ORIGINS {
            assert_eq!(row(origin), 1, "{origin:?}");
            assert_eq!(may_wake(origin), wakes);
            assert_eq!(stored_may_wake(Some(origin.as_str())), wakes);
            assert_eq!(
                wakes,
                !matches!(origin, Origin::Thread | Origin::SelfStarted),
                "{origin:?}"
            );
        }
        // The words a record shows are the stored ones, each once.
        let mut stored: Vec<&str> = ORIGINS.iter().map(|(origin, _)| origin.as_str()).collect();
        let mut shown = zuse_protocol::messages::origin::ALL.to_vec();
        stored.sort_unstable();
        shown.sort_unstable();
        assert_eq!(stored, shown);
        assert!(stored_may_wake(None), "from before origins were stored");
        assert!(!stored_may_wake(Some("somebody-new")));
    }

    #[test]
    fn a_message_asks_three_times_and_never_before_its_time() {
        let mut message = Wanting {
            session: "s".into(),
            message: "m".into(),
            actor: "a".into(),
            queued: true,
            attempts: 0,
            next_at: None,
        };
        assert!(message.due(0));
        message.attempts = 2;
        message.next_at = Some(100);
        assert!(!message.due(99) && message.due(100));
        message.attempts = 3;
        assert!(!message.due(1_000));
    }

    #[test]
    fn only_a_computer_that_sleeps_or_lost_its_setup_to_the_network_is_down() {
        let computer = |state: &str, desired: &str| json!({"state":state,"desired_state":desired,"request_config":{}});
        assert!(down(&computer("paused", "paused")));
        assert!(down(&computer("pausing", "paused")));
        for (state, desired) in [
            ("ready", "ready"),
            ("provisioning", "ready"),
            ("starting", "ready"),
            ("setup", "ready"),
            ("ready", "paused"),
            ("archived", "archived"),
            ("deleting", "deleted"),
        ] {
            assert!(!down(&computer(state, desired)), "{state} {desired}");
        }
    }

    #[test]
    fn a_sealed_message_is_asked_for_again_until_its_computer_runs_or_its_wakes_are_used() {
        let computer = |state: &str, desired: &str| json!({"state":state,"desired_state":desired,"request_config":{}});
        let (asleep, starting, up) = (
            computer("paused", "paused"),
            computer("provisioning", "ready"),
            computer("ready", "ready"),
        );
        for wake in [
            Wake::Later,
            Wake::Failed(UNAVAILABLE),
            Wake::Refused(NO_PLAN),
            Wake::Started(json!({})),
            Wake::Underway(json!({})),
        ] {
            assert!(wake.again(&asleep), "{wake:?}");
        }
        assert!(!Wake::GaveUp(UNAVAILABLE).again(&asleep));
        assert!(Wake::NotWanted.again(&starting));
        assert!(!Wake::NotWanted.again(&asleep) && !Wake::NotWanted.again(&up));
    }

    #[test]
    fn what_waits_says_why_and_old_apps_get_their_wake_words() {
        assert_eq!(Wake::NotWanted.held(), None);
        assert_eq!(Wake::Started(json!({"state":"waking"})).held(), None);
        assert_eq!(Wake::Later.held(), Some(QUEUE_COMPUTER_ASLEEP));
        assert_eq!(
            Wake::Failed(UNAVAILABLE).held(),
            Some(QUEUE_COMPUTER_ASLEEP)
        );
        assert_eq!(
            Wake::GaveUp(UNAVAILABLE).held(),
            Some(zuse_protocol::messages::held::COMPUTER_NEEDS_ATTENTION),
            "stored as the reason"
        );
        assert_eq!(
            held::reason(Wake::GaveUp(UNAVAILABLE).held().unwrap()),
            Some(zuse_protocol::messages::held::COMPUTER_NEEDS_ATTENTION)
        );
        assert_eq!(
            held::queue_error(Wake::GaveUp(UNAVAILABLE).held().unwrap()),
            QUEUE_COMPUTER_ASLEEP,
            "released apps word it as asleep"
        );
        assert_eq!(
            held::reason(Wake::Refused(NO_PLAN).held().unwrap()),
            Some(zuse_protocol::messages::held::PLAN_OR_CREDITS_NEEDED)
        );
        assert_eq!(
            Wake::Failed(UNAVAILABLE).reply().unwrap(),
            json!({"state":"held","reason":UNAVAILABLE})
        );
        assert_eq!(
            Wake::Started(json!({"state":"waking"})).reply().unwrap()["state"],
            "waking"
        );
    }
}
