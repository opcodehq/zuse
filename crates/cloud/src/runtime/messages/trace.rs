//! The timeline of a message (`zuse_rust_message_events`, migration 0118)
//! and its log lines, written where its state changes: each writer of
//! [`super::transitions`], the wake rule, a refusal and the release of its
//! files call here once. One call logs the line and stores the row
//! (`zuse_message_trace::store::record_in`).
//!
//! Nothing here decides anything about a message, and nothing here can fail
//! one: every read and write runs in its own savepoint and an error is logged
//! and dropped.

use super::*;
pub(in crate::runtime) use zuse_message_trace::{Event, store::Detail};
use zuse_message_trace::{
    Ids, code,
    store::{self, Record},
};
use zuse_protocol::messages::held as reasons;

/// Which message an event is about, as its writer knows it.
#[derive(Clone, Copy)]
pub(in crate::runtime) enum Of<'a> {
    Message {
        session: &'a str,
        message: &'a str,
    },
    /// By the id of its place in the queue.
    Queued {
        session: &'a str,
        queue: &'a str,
    },
    /// By one of its attempts. A command that is no message's has no
    /// timeline.
    Command(&'a str),
}

/// `(conversation, message, attempt, command)` as stored now.
type Found = (String, Option<String>, Option<i32>, Option<String>);

async fn find(conn: &mut sqlx::PgConnection, workspace: &str, of: Of<'_>) -> Option<Found> {
    const BY_MESSAGE: &str = "SELECT session_id,message_id,attempt,claimed_command_id FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND session_id=$2 AND message_id=$3";
    const BY_QUEUE: &str = "SELECT session_id,message_id,attempt,claimed_command_id FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND session_id=$2 AND queue_id=$3";
    let found: Result<Option<Found>, sqlx::Error> = async {
        // A savepoint: a read that fails leaves the caller's transaction as
        // it was.
        let mut savepoint = sqlx::Acquire::begin(&mut *conn).await?;
        let found = match of {
            Of::Message { session, message } => {
                sqlx::query_as(BY_MESSAGE)
                    .bind(workspace).bind(session).bind(message).fetch_optional(&mut *savepoint).await
            }
            Of::Queued { session, queue } => {
                sqlx::query_as(BY_QUEUE)
                    .bind(workspace).bind(session).bind(queue).fetch_optional(&mut *savepoint).await
            }
            Of::Command(command) => {
                sqlx::query_as("SELECT e.session_id,COALESCE(q.message_id,e.message_id),q.attempt,e.command_id FROM zuse_rust_task_command_execution e LEFT JOIN zuse_rust_task_command_queue q ON q.workspace_id=e.workspace_id AND q.session_id=e.session_id AND q.claimed_command_id=e.command_id WHERE e.workspace_id=$1 AND e.command_id=$2")
                    .bind(workspace).bind(command).fetch_optional(&mut *savepoint).await
            }
        };
        match found {
            Ok(found) => savepoint.commit().await.map(|()| found),
            Err(error) => {
                savepoint.rollback().await?;
                Err(error)
            }
        }
    }
    .await;
    match (found, of) {
        (Ok(Some(found)), _) => Some(found),
        // Named by its own ids: they are enough.
        (Ok(None), Of::Message { session, message }) => {
            Some((session.to_owned(), Some(message.to_owned()), None, None))
        }
        (Ok(None), _) => None,
        (Err(error), _) => {
            let sqlstate = error.as_database_error().and_then(|error| error.code());
            tracing::warn!(
                workspace,
                sqlstate = sqlstate.as_deref().unwrap_or("none"),
                "message event not recordable: its message was not read"
            );
            None
        }
    }
}

/// One event of a message, with what else is known about it. `reason` is a
/// code; one that is not shaped like a code is left out, the event stays.
#[allow(clippy::too_many_arguments)]
pub(in crate::runtime) async fn note_with_tx(
    conn: &mut sqlx::PgConnection,
    workspace: &str,
    of: Of<'_>,
    event: Event,
    reason: Option<&str>,
    took: Option<i64>,
    detail: Detail,
    now: i64,
) {
    let Some((session, Some(message), attempt, command)) = find(conn, workspace, of).await else {
        return;
    };
    let mut ids = Ids::new(workspace, &session, &message);
    ids.attempt = attempt;
    ids.command = command.as_deref();
    let mut record = Record::new(event, ids, now).detail(detail);
    record.code = reason.filter(|reason| code::valid(reason));
    record.duration_ms = took;
    store::record_in(conn, &record).await;
}

/// One event of a message.
pub(in crate::runtime) async fn note_tx(
    conn: &mut sqlx::PgConnection,
    workspace: &str,
    of: Of<'_>,
    event: Event,
    reason: Option<&str>,
    now: i64,
) {
    note_with_tx(conn, workspace, of, event, reason, None, Detail::new(), now).await;
}

/// A message waits for `cause` (a stored code, `held.rs`), or no longer
/// does. The row carries the reason a person is shown for it, or the code
/// itself when there is none.
pub(in crate::runtime) async fn hold_tx(
    conn: &mut sqlx::PgConnection,
    workspace: &str,
    of: Of<'_>,
    cause: Option<&str>,
    now: i64,
) {
    let Some(cause) = cause else {
        return note_tx(conn, workspace, of, Event::Released, None, now).await;
    };
    let detail = Detail::new().word("cause", cause);
    note_with_tx(
        conn,
        workspace,
        of,
        Event::Held,
        Some(held::reason(cause).unwrap_or(cause)),
        None,
        detail,
        now,
    )
    .await;
}

/// A message just accepted waits for something no row says: the turn that
/// runs, or the message before it. (What a row does say, its writer noted.)
pub(in crate::runtime) async fn waits_tx(
    conn: &mut sqlx::PgConnection,
    workspace: &str,
    session: &str,
    receipt: &zuse_protocol::messages::Receipt,
    now: i64,
) {
    let reason = receipt.held_reason.as_deref();
    if let Some(reason) =
        reason.filter(|reason| [reasons::TURN_RUNNING, reasons::EARLIER_MESSAGE].contains(reason))
    {
        let of = Of::Message {
            session,
            message: &receipt.message_id,
        };
        note_tx(conn, workspace, of, Event::Held, Some(reason), now).await;
    }
}

/// What the computer reports about an attempt, before it is written: each
/// change of its state is an event of its message, and so is its first act.
pub(in crate::runtime) async fn reported_tx(
    conn: &mut sqlx::PgConnection,
    workspace: &str,
    report: &transitions::Reported<'_>,
    now: i64,
) {
    use wire::ExecutionState::*;
    let before: Result<Option<(String, Option<bool>, Option<i64>, i64)>, sqlx::Error> = async {
        let mut savepoint = sqlx::Acquire::begin(&mut *conn).await?;
        let before = sqlx::query_as("SELECT state,acted,started_at,COALESCE(runtime_revision,0)::bigint FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND command_id=$2 AND message_id IS NOT NULL")
            .bind(workspace).bind(report.command).fetch_optional(&mut *savepoint).await;
        match before {
            Ok(before) => savepoint.commit().await.map(|()| before),
            Err(error) => {
                savepoint.rollback().await?;
                Err(error)
            }
        }
    }
    .await;
    let Ok(Some((state, acted, started, revision))) = before else {
        return;
    };
    let of = Of::Command(report.command);
    let (event, word) = match report.state {
        Queued => (None, "queued"),
        Starting => (Some(Event::Claimed), "starting"),
        Running => (Some(Event::Started), "running"),
        WaitingInput => (Some(Event::WaitingInput), "waiting-input"),
        Completed => (Some(Event::Finished), "completed"),
        Cancelled => (Some(Event::Cancelled), "cancelled"),
        Failed => (Some(Event::Failed), "failed"),
        OutcomeUnknown => (Some(Event::Interrupted), "outcome-unknown"),
    };
    // Said before its end, so a turn that acts and ends in one report reads
    // in the order it happened. Once: an attempt whose computer did not say
    // at first stays unknown (`report_tx`), and is not said to act.
    let unsaid = acted == Some(false) || (acted.is_none() && revision == 0);
    if report.acted == Some(true) && unsaid {
        note_tx(conn, workspace, of, Event::Acted, None, now).await;
    }
    if let Some(event) = event.filter(|_| state != word) {
        let took = started
            .filter(|_| report.state.terminal())
            .map(|started| now - started);
        note_with_tx(
            conn,
            workspace,
            of,
            event,
            report.code,
            took,
            Detail::new(),
            now,
        )
        .await;
    }
}

impl RuntimeControl {
    /// The message route refused `message`: nothing of it is kept but this.
    /// Outside any transaction, since the refusal rolled its own back. A
    /// refusal that says the sender has no business with the conversation is
    /// logged and not stored: nobody writes into a timeline that is not
    /// theirs.
    pub(super) async fn refused(
        &self,
        workspace: &str,
        session: &str,
        message: &str,
        refused: &ApiError,
        now: i64,
    ) {
        use zuse_protocol::messages::RefusalReason::{ConversationUnavailable, NotAllowed};
        let Some(refusal) = refusal::refusal_of(refused, Some(message)) else {
            return;
        };
        let reason = serde_json::to_value(refusal.reason).ok();
        let reason = reason.as_ref().and_then(|reason| reason.as_str());
        if matches!(refusal.reason, NotAllowed | ConversationUnavailable) {
            zuse_message_trace::line::emit(
                Event::Refused,
                Ids::new(workspace, session, message),
                reason,
                None,
            );
            return;
        }
        let mut record = Record::new(Event::Refused, Ids::new(workspace, session, message), now)
            .detail(Detail::new().word("cause", refused.code));
        record.code = reason.filter(|reason| code::valid(reason));
        let stored = async {
            let mut conn = self.pool.acquire().await.ok()?;
            Some(store::record_in(&mut *conn, &record).await)
        };
        if stored.await.is_none() {
            zuse_message_trace::line::emit(Event::Refused, record.ids, record.code, None);
        }
    }

    /// One pass of the worker: messages that sit where none should become
    /// operator alerts (and alerts of ones that moved on are resolved), and
    /// rows past their retention are removed. Reads and writes the timeline
    /// and the alerts only.
    pub async fn watch_messages_once(&self, now: i64) -> Result<usize, ApiError> {
        let stuck = store::stuck(&self.pool, now, &store::Limits::default(), 1_000).await?;
        let mut conn = self.pool.acquire().await?;
        let open = store::alert(&mut *conn, &stuck, now).await?;
        // Bounded: what is left goes with the next pass.
        for _ in 0..10 {
            if store::prune(&mut *conn, now, 1_000).await? == 0 {
                break;
            }
        }
        Ok(open)
    }
}

#[cfg(test)]
mod tests {
    use crate::runtime::messages::{held, refusal};
    use zuse_message_trace::code::{self, Class};
    use zuse_protocol::messages::{RefusalReason, held as reasons};

    fn refusals() -> Vec<String> {
        use RefusalReason::*;
        // A new reason does not compile here until it is listed.
        let listed = |reason: RefusalReason| match reason {
            Invalid
            | NotAllowed
            | ConversationUnavailable
            | ModelNotOffered
            | AgentNotConnected
            | FileMissing
            | PlanOrCreditsNeeded
            | MessageChanged => true,
            Other => false,
        };
        [
            Invalid,
            NotAllowed,
            ConversationUnavailable,
            ModelNotOffered,
            AgentNotConnected,
            FileMissing,
            PlanOrCreditsNeeded,
            MessageChanged,
            Other,
        ]
        .into_iter()
        .filter(|reason| listed(*reason))
        .map(|reason| {
            serde_json::to_value(reason)
                .unwrap()
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect()
    }

    /// What a person is shown for a message that waits or was refused is
    /// worded in one table: every reason the server can send has a row.
    #[test]
    fn every_reason_a_message_waits_or_is_refused_for_has_a_code() {
        let reasons = reasons::ALL.iter().map(|reason| (*reason).to_owned());
        let missing: Vec<String> = reasons
            .chain(refusals())
            .filter(|reason| code::lookup(reason).is_none())
            .collect();
        assert!(missing.is_empty(), "no row in code::CODES for {missing:?}");
    }

    /// A wake refused for the plan holds its messages with a code of class
    /// `plan`: the person is told to look at the plan, not at the computer.
    #[test]
    fn a_message_held_for_the_plan_is_of_class_plan() {
        for refused in ["cloud_entitlement_required", "workspace_plan_required"] {
            let shown = held::reason(refused).unwrap();
            assert_eq!(shown, reasons::PLAN_OR_CREDITS_NEEDED);
            assert_eq!(
                code::lookup(shown).map(|code| code.class),
                Some(Class::Plan)
            );
        }
    }

    /// One implementation of the reference: what the routes answer is what
    /// the shared vectors say, for every id in them.
    #[test]
    fn the_routes_answer_the_shared_reference_vectors() {
        let vectors: Vec<serde_json::Value> = serde_json::from_str(include_str!(
            "../../../../message-trace/fixtures/references.json"
        ))
        .unwrap();
        assert!(vectors.len() >= 5);
        for vector in vectors {
            let id = vector["messageId"].as_str().unwrap();
            let refused = refusal::refusal_of(
                &crate::error::ApiError::conflict("cloud_task_queue_changed"),
                Some(id),
            )
            .unwrap();
            assert_eq!(refused.reference.as_deref(), vector["ref"].as_str(), "{id}");
            assert_eq!(
                crate::runtime::messages::reference(id),
                zuse_message_trace::ref_of(id)
            );
        }
    }
}
