//! The only SQL that writes a message's state. Each function is one
//! transition; callers pass what they learned and hold the workspace lock.
use super::trace::Event;
use super::*;
use zuse_protocol::cloud_commands::{AcknowledgmentState, RuntimeAcknowledgment};
use zuse_protocol::failure_class::FailureClass;
use zuse_protocol::messages::held::MOVING;

/// Attempts that have not ended.
const OPEN: &str = "('queued','starting','running','waiting-input')";

/// The code of a message a Stop ended before its agent read it
/// (`FailureClass::Stopped`).
pub(in crate::runtime) const STOPPED: &str = "stopped";
/// Why a message waits again that was taken back before a computer had it: for
/// a Stop, or behind one that was lost and runs again ([`taken_back_tx`]).
pub(in crate::runtime) const UNSENT: &str = "stopped-before-sent";

/// `c`, the command of the attempt `e`, sent a message into a running turn.
const JOINS: &str = "e.message_id IS NOT NULL AND c.lane='task-control:'||e.session_id AND c.envelope->>'kind'='zuse.session.steer'";
/// `s` is a Stop that was for something: one that found nothing to stop asks
/// nothing of the computer. The one a released app's Send now brings along
/// has no action of its own, but a message that waits for it.
pub(in crate::runtime) const AIMED: &str = "s.envelope->>'kind'='zuse.session.interrupt' AND (EXISTS(SELECT 1 FROM zuse_rust_task_command_actions a WHERE a.workspace_id=s.workspace_id AND a.command_id=s.command_id AND a.acceptance->>'interruptCommandId' IS NOT NULL) OR EXISTS(SELECT 1 FROM zuse_rust_task_command_execution d WHERE d.workspace_id=s.workspace_id AND d.wait_for_control_id=s.command_id))";
/// How a Stop ends an attempt `e` that never started, whether or not it was
/// pressed for that one: no transcript has the message, so it stays in its
/// place, stopped, for a person to send again. `$3` is [`STOPPED`].
const STOPS: &str = "UPDATE zuse_rust_task_command_execution e SET state='outcome-unknown',error_code=$3,unknown_reviewed=true,notice_open=true,finished_at=$4,updated_at=$4";
/// The attempt `e` (its command is `c`) was given to the computer before a
/// Stop, never started, and never will: the computer says that the Stop is
/// done, and what ran before the message is over. Given before the Stop is
/// known for sure of what was sent into the turn, because a conversation's
/// controls reach the computer in the order they were sent; and of any other
/// message whose computer had confirmed it when the Stop was pressed.
/// Computers up to 0.29.4 drop such a message without a word.
pub(in crate::runtime) static DROPPED: std::sync::LazyLock<String> = std::sync::LazyLock::new(
    || {
        format!(
            "e.message_id IS NOT NULL AND e.state IN ('queued','starting') AND e.started_at IS NULL AND c.ever_leased \
             AND EXISTS(SELECT 1 FROM zuse_rust_mailbox_commands s JOIN zuse_rust_task_command_execution se ON se.workspace_id=s.workspace_id AND se.command_id=s.command_id WHERE s.workspace_id=e.workspace_id AND s.lane='task-control:'||e.session_id AND se.state='completed' AND ((c.lane=s.lane AND c.workspace_sequence<s.workspace_sequence) OR e.delivered_at<=s.accepted_at) AND {AIMED}) \
             AND NOT EXISTS(SELECT 1 FROM zuse_rust_task_command_execution o LEFT JOIN zuse_rust_mailbox_commands oc ON oc.workspace_id=o.workspace_id AND oc.command_id=o.command_id WHERE o.workspace_id=e.workspace_id AND o.session_id=e.session_id AND o.message_id IS NOT NULL AND o.command_id<>e.command_id AND CASE WHEN oc.command_id IS NULL THEN o.created_at<=e.created_at ELSE oc.workspace_sequence<c.workspace_sequence END AND (o.state IN ('running','waiting-input') OR (o.state IN ('queued','starting') AND (oc.command_id IS NULL OR (oc.ever_leased AND oc.lane LIKE 'task-execution:%')))))"
        )
    },
);

/// A message's own row, sealed under its `queue_id`.
pub(in crate::runtime) struct Row<'a> {
    pub workspace: &'a str,
    pub session: &'a str,
    pub queue_id: &'a str,
    pub message_id: &'a str,
    pub actor_id: &'a str,
    pub actor: Option<Value>,
    pub hold_for_turn_end: bool,
    /// Sent to join the running turn, when it can.
    pub joins_turn: bool,
    pub ciphertext: String,
    pub origin: Option<&'static str>,
    pub now: i64,
}

/// A message that waits, last in its conversation's queue, and its revision.
/// One that left with its conversation and came back takes over its own row.
/// `None` when it already waits, was sent or was cancelled, or its queue id is
/// another message's.
pub(in crate::runtime) async fn waiting_tx(
    conn: &mut sqlx::PgConnection,
    row: &Row<'_>,
) -> Result<Option<i64>, ApiError> {
    const LAST: &str = "(SELECT COALESCE(MAX(position),0)+1 FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND session_id=$2)";
    let again: Option<i64> = sqlx::query_scalar(&format!("UPDATE zuse_rust_task_command_queue q SET state='queued',claimed_command_id=NULL,queue_id=$3,actor_id=$5,actor=$6,revision=revision+1,position={LAST},hold_for_turn_end=$7,ciphertext=$8,origin=$9,joins_turn=$11,retry_cause=NULL,held_reason=NULL,settings_kept=NULL,wake_attempts=0,wake_next_at=NULL,cancelled_at=NULL,edit_lease_hash=NULL,edit_actor_id=NULL,edit_device_id=NULL,edit_instance_id=NULL,edit_expires_at=NULL,created_at=$10,updated_at=$10 WHERE workspace_id=$1 AND session_id=$2 AND message_id=$4 AND state='deleted' AND cancelled_at IS NULL AND NOT EXISTS(SELECT 1 FROM zuse_rust_task_command_queue other WHERE other.workspace_id=$1 AND other.session_id=$2 AND other.queue_id=$3 AND other.message_id<>$4) RETURNING revision::bigint"))
        .bind(row.workspace).bind(row.session).bind(row.queue_id).bind(row.message_id).bind(row.actor_id).bind(&row.actor)
        .bind(row.hold_for_turn_end).bind(&row.ciphertext).bind(row.origin).bind(row.now).bind(row.joins_turn).fetch_optional(&mut *conn).await?;
    let of = trace::Of::Message {
        session: row.session,
        message: row.message_id,
    };
    if again.is_some() {
        trace::note_tx(conn, row.workspace, of, Event::Accepted, None, row.now).await;
        return Ok(again);
    }
    let added = sqlx::query(&format!("INSERT INTO zuse_rust_task_command_queue(workspace_id,session_id,queue_id,message_id,actor_id,actor,revision,position,state,hold_for_turn_end,ciphertext,origin,created_at,updated_at,joins_turn) VALUES($1,$2,$3,$4,$5,$6,1,{LAST},'queued',$7,$8,$9,$10,$10,$11) ON CONFLICT DO NOTHING"))
        .bind(row.workspace).bind(row.session).bind(row.queue_id).bind(row.message_id).bind(row.actor_id).bind(&row.actor)
        .bind(row.hold_for_turn_end).bind(&row.ciphertext).bind(row.origin).bind(row.now).bind(row.joins_turn).execute(&mut *conn).await?;
    if added.rows_affected() == 1 {
        trace::note_tx(conn, row.workspace, of, Event::Accepted, None, row.now).await;
    }
    Ok((added.rows_affected() == 1).then_some(1))
}

/// A waiting message is to join the running turn once it can.
pub(in crate::runtime) async fn joins_tx(
    conn: &mut sqlx::PgConnection,
    workspace: &str,
    session: &str,
    queue_id: &str,
) -> Result<(), ApiError> {
    sqlx::query("UPDATE zuse_rust_task_command_queue SET joins_turn=true WHERE workspace_id=$1 AND session_id=$2 AND queue_id=$3 AND state='queued' AND NOT joins_turn")
        .bind(workspace).bind(session).bind(queue_id).execute(conn).await?;
    Ok(())
}

/// A message sealed as `command` the moment it was accepted. One that left
/// with its conversation and came back takes over its own row, so the
/// conversation never has two under one id. False when it already waits, was
/// sent or was cancelled.
pub(in crate::runtime) async fn sent_at_once_tx(
    conn: &mut sqlx::PgConnection,
    row: &Row<'_>,
    command: &str,
) -> Result<bool, ApiError> {
    let added = sqlx::query("INSERT INTO zuse_rust_task_command_queue AS q(workspace_id,session_id,queue_id,message_id,actor_id,actor,revision,position,state,claimed_command_id,hold_for_turn_end,ciphertext,origin,created_at,updated_at) VALUES($1,$2,$3,$4,$5,$6,1,0,'claimed',$7,false,$8,$9,$10,$10) ON CONFLICT(workspace_id,session_id,message_id) DO UPDATE SET state='claimed',claimed_command_id=EXCLUDED.claimed_command_id,queue_id=EXCLUDED.queue_id,ciphertext=EXCLUDED.ciphertext,actor_id=EXCLUDED.actor_id,actor=EXCLUDED.actor,origin=EXCLUDED.origin,joins_turn=false,revision=q.revision+1,retry_cause=NULL,held_reason=NULL,settings_kept=NULL,wake_attempts=0,wake_next_at=NULL,cancelled_at=NULL,edit_lease_hash=NULL,edit_actor_id=NULL,edit_device_id=NULL,edit_instance_id=NULL,edit_expires_at=NULL,updated_at=EXCLUDED.updated_at WHERE q.state='deleted' AND q.cancelled_at IS NULL")
        .bind(row.workspace).bind(row.session).bind(row.queue_id).bind(row.message_id).bind(row.actor_id).bind(&row.actor)
        .bind(command).bind(&row.ciphertext).bind(row.origin).bind(row.now).execute(&mut *conn).await?;
    if added.rows_affected() == 1 {
        let of = trace::Of::Message {
            session: row.session,
            message: row.message_id,
        };
        trace::note_tx(conn, row.workspace, of, Event::Accepted, None, row.now).await;
    }
    Ok(added.rows_affected() == 1)
}

/// A waiting message is sealed as `command`.
pub(in crate::runtime) async fn sent_tx(
    conn: &mut sqlx::PgConnection,
    workspace: &str,
    session: &str,
    queue_id: &str,
    command: &str,
    now: i64,
) -> Result<bool, ApiError> {
    let sent = sqlx::query("UPDATE zuse_rust_task_command_queue SET state='claimed',claimed_command_id=$4,held_reason=NULL,updated_at=$5 WHERE workspace_id=$1 AND session_id=$2 AND queue_id=$3 AND state='queued'")
        .bind(workspace).bind(session).bind(queue_id).bind(command).bind(now).execute(&mut *conn).await?;
    if sent.rows_affected() == 1 {
        let of = trace::Of::Queued {
            session,
            queue: queue_id,
        };
        trace::note_tx(conn, workspace, of, Event::Released, None, now).await;
    }
    Ok(sent.rows_affected() == 1)
}

/// Why the conversation's first waiting message waits. Written only when it
/// changed, so a queue that keeps waiting says nothing new.
pub(in crate::runtime) async fn hold_first_tx(
    conn: &mut sqlx::PgConnection,
    workspace: &str,
    session: &str,
    code: Option<&str>,
    now: i64,
) -> Result<(), ApiError> {
    let changed: Option<String> = sqlx::query_scalar(&format!("UPDATE zuse_rust_task_command_queue SET held_reason=$3,updated_at=$4 WHERE workspace_id=$1 AND session_id=$2 AND queue_id=({}) AND held_reason IS DISTINCT FROM $3 RETURNING message_id", *promote::FRONT))
        .bind(workspace).bind(session).bind(code).bind(now).fetch_optional(&mut *conn).await?;
    if let Some(message) = &changed {
        let of = trace::Of::Message { session, message };
        trace::hold_tx(conn, workspace, of, code, now).await;
    }
    Ok(())
}

/// Why a message sealed for its computer waits for that computer to start, or
/// `None` once it starts. Written only when it changed.
pub(in crate::runtime) async fn hold_sealed_tx(
    conn: &mut sqlx::PgConnection,
    workspace: &str,
    session: &str,
    message: &str,
    code: Option<&str>,
    now: i64,
) -> Result<(), ApiError> {
    let changed = sqlx::query("UPDATE zuse_rust_task_command_queue SET held_reason=$4,updated_at=$5 WHERE workspace_id=$1 AND session_id=$2 AND message_id=$3 AND state='claimed' AND held_reason IS DISTINCT FROM $4")
        .bind(workspace).bind(session).bind(message).bind(code).bind(now).execute(&mut *conn).await?;
    if changed.rows_affected() == 1 {
        let of = trace::Of::Message { session, message };
        trace::hold_tx(conn, workspace, of, code, now).await;
    }
    Ok(())
}

/// A wake of their computer was started, or could not start, for these
/// messages (`sessions[i]`, `messages[i]`): each has used one of its wakes.
/// The next is not asked for before `soon` after the first, `later` after any
/// other.
pub(in crate::runtime) async fn wake_tried_tx(
    conn: &mut sqlx::PgConnection,
    workspace: &str,
    sessions: &[String],
    messages: &[String],
    soon: i64,
    later: i64,
) -> Result<(), ApiError> {
    sqlx::query("UPDATE zuse_rust_task_command_queue q SET wake_attempts=q.wake_attempts+1,wake_next_at=CASE WHEN q.wake_attempts=0 THEN $4 ELSE $5 END FROM unnest($2::text[],$3::text[]) AS tried(session_id,message_id) WHERE q.workspace_id=$1 AND q.session_id=tried.session_id AND q.message_id=tried.message_id")
        .bind(workspace).bind(sessions).bind(messages).bind(soon).bind(later).execute(conn).await?;
    Ok(())
}
/// A person asked for the message again: it may wake its computer as a new
/// one may.
pub(in crate::runtime) async fn wake_anew_tx(
    conn: &mut sqlx::PgConnection,
    workspace: &str,
    session: &str,
    message: &str,
) -> Result<(), ApiError> {
    sqlx::query("UPDATE zuse_rust_task_command_queue SET wake_attempts=0,wake_next_at=NULL WHERE workspace_id=$1 AND session_id=$2 AND message_id=$3 AND (wake_attempts<>0 OR wake_next_at IS NOT NULL)")
        .bind(workspace).bind(session).bind(message).execute(conn).await?;
    Ok(())
}

/// One command's execution row: a message's attempt, or a control
/// (`message` is `None`).
pub(in crate::runtime) struct Sealed<'a> {
    pub workspace: &'a str,
    pub command: &'a str,
    pub session: &'a str,
    pub message: Option<&'a str>,
    pub fingerprint: &'a str,
    pub presentation: String,
    pub now: i64,
}
pub(in crate::runtime) async fn attempt_tx(
    conn: &mut sqlx::PgConnection,
    sealed: Sealed<'_>,
) -> Result<(), ApiError> {
    sqlx::query("INSERT INTO zuse_rust_task_command_execution(workspace_id,command_id,session_id,message_id,fingerprint,state,presentation_ciphertext,created_at,updated_at) VALUES($1,$2,$3,$4,$5,'queued',$6,$7,$7)")
        .bind(sealed.workspace).bind(sealed.command).bind(sealed.session).bind(sealed.message)
        .bind(sealed.fingerprint).bind(sealed.presentation).bind(sealed.now).execute(conn).await?;
    Ok(())
}
/// A turn its computer started itself, as that computer first tells of it:
/// the message, sealed as `command`, and its attempt, already with the
/// computer (`generation`, `disk`) and not yet running. Its reports move it on
/// from there. False, and nothing written, when the conversation has the
/// message already: telling twice is telling once.
pub(in crate::runtime) async fn self_started_tx(
    conn: &mut sqlx::PgConnection,
    row: &Row<'_>,
    attempt: &Sealed<'_>,
    generation: i64,
    disk: &str,
) -> Result<bool, ApiError> {
    let added = sqlx::query("WITH message AS (INSERT INTO zuse_rust_task_command_queue(workspace_id,session_id,queue_id,message_id,actor_id,actor,revision,position,state,claimed_command_id,hold_for_turn_end,ciphertext,origin,created_at,updated_at) SELECT $1,$2,$3,$4,$5,$6,1,0,'claimed',$7,false,$8,$9,$10,$10 WHERE NOT EXISTS(SELECT 1 FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND session_id=$2 AND (message_id=$4 OR queue_id=$3)) ON CONFLICT DO NOTHING RETURNING 1) INSERT INTO zuse_rust_task_command_execution(workspace_id,command_id,session_id,message_id,fingerprint,state,runtime_generation,storage_incarnation_id,presentation_ciphertext,delivered_at,created_at,updated_at) SELECT $1,$7,$2,$4,$11,'starting',$12,$13,$14,$10,$10,$10 FROM message ON CONFLICT DO NOTHING")
        .bind(row.workspace).bind(row.session).bind(row.queue_id).bind(row.message_id).bind(row.actor_id).bind(&row.actor)
        .bind(attempt.command).bind(&row.ciphertext).bind(row.origin).bind(row.now)
        .bind(attempt.fingerprint).bind(generation).bind(disk).bind(&attempt.presentation).execute(&mut *conn).await?;
    if added.rows_affected() == 1 {
        let of = trace::Of::Message {
            session: row.session,
            message: row.message_id,
        };
        trace::note_tx(conn, row.workspace, of, Event::Accepted, None, row.now).await;
    }
    Ok(added.rows_affected() == 1)
}
/// A waiting message removed by a person.
pub(in crate::runtime) async fn remove_tx(
    conn: &mut sqlx::PgConnection,
    workspace: &str,
    session: &str,
    queue_id: &str,
    now: i64,
) -> Result<bool, ApiError> {
    let removed = sqlx::query("UPDATE zuse_rust_task_command_queue SET state='deleted',cancelled_at=$4,held_reason=NULL,revision=revision+1,edit_lease_hash=NULL,edit_actor_id=NULL,edit_device_id=NULL,edit_instance_id=NULL,edit_expires_at=NULL,updated_at=$4 WHERE workspace_id=$1 AND session_id=$2 AND queue_id=$3 AND state='queued'")
        .bind(workspace).bind(session).bind(queue_id).bind(now).execute(&mut *conn).await?;
    if removed.rows_affected() == 1 {
        let of = trace::Of::Queued {
            session,
            queue: queue_id,
        };
        trace::note_tx(conn, workspace, of, Event::Cancelled, None, now).await;
    }
    Ok(removed.rows_affected() == 1)
}

/// What a thread's Intern sent there and the thread has not begun ends, in
/// `session` or in all: the Intern stopped the thread, or the thread is
/// archived, and the thread's next message would run it after all. What anyone
/// else sent goes on waiting. Returns the rows' queue ids.
pub(in crate::runtime) async fn withdraw_tx(
    conn: &mut sqlx::PgConnection,
    workspace: &str,
    session: Option<&str>,
    now: i64,
) -> Result<Vec<String>, ApiError> {
    let withdrawn: Vec<(String, String)> = sqlx::query_as("UPDATE zuse_rust_task_command_queue SET state='deleted',cancelled_at=$4,held_reason=NULL,revision=revision+1,edit_lease_hash=NULL,edit_actor_id=NULL,edit_device_id=NULL,edit_instance_id=NULL,edit_expires_at=NULL,updated_at=$4 WHERE workspace_id=$1 AND ($2::text IS NULL OR session_id=$2) AND origin=$3 AND state='queued' RETURNING session_id,queue_id")
        .bind(workspace).bind(session).bind(super::Origin::OwnThread.as_str()).bind(now).fetch_all(&mut *conn).await?;
    for (session, queue) in &withdrawn {
        let of = trace::Of::Queued { session, queue };
        trace::note_tx(conn, workspace, of, Event::Cancelled, None, now).await;
    }
    Ok(withdrawn.into_iter().map(|(_, queue)| queue).collect())
}

/// A cancel for an id this conversation has never seen: the id is remembered
/// as cancelled, so the message can never run when it arrives after all. It
/// says nothing (an empty sealed input) and no read shows it unless asked for
/// by its id. False when the conversation has the id.
pub(in crate::runtime) async fn tombstone_tx(
    conn: &mut sqlx::PgConnection,
    workspace: &str,
    session: &str,
    message: &str,
    actor: &str,
    now: i64,
) -> Result<bool, ApiError> {
    let added = sqlx::query("INSERT INTO zuse_rust_task_command_queue(workspace_id,session_id,queue_id,message_id,actor_id,revision,position,state,hold_for_turn_end,ciphertext,cancelled_at,created_at,updated_at) VALUES($1,$2,$3,$3,$4,1,0,'deleted',false,'',$5,$5,$5) ON CONFLICT DO NOTHING")
        .bind(workspace).bind(session).bind(message).bind(actor).bind(now).execute(&mut *conn).await?;
    if added.rows_affected() == 1 {
        let of = trace::Of::Message { session, message };
        trace::note_tx(conn, workspace, of, Event::Cancelled, None, now).await;
    }
    Ok(added.rows_affected() == 1)
}

/// Which sealed attempts to cancel before a computer leased them.
pub(in crate::runtime) enum Unsent<'a> {
    /// A person removed this one: it is gone.
    Removed { command: &'a str },
    /// They waited for this control, which was not carried out.
    Behind { control: &'a str },
}
/// Cancel attempts no computer ever leased, on both of their records, and
/// name them. An attempt a computer may have seen is left to its report.
pub(in crate::runtime) async fn cancel_tx(
    tx: &mut Transaction<'_, Postgres>,
    workspace: &str,
    which: Unsent<'_>,
    now: i64,
) -> Result<Vec<String>, ApiError> {
    let (column, value, code, mailbox) = match which {
        Unsent::Removed { command } => (
            "command_id",
            command,
            "cancelled-before-dispatch",
            "state='cancelled',category='cancelled-before-dispatch',lease_token=NULL,lease_deadline=NULL",
        ),
        Unsent::Behind { control } => (
            "wait_for_control_id",
            control,
            "interrupt-admission-unconfirmed",
            "state='cancelled',category='interrupt-admission-unconfirmed',lease_token=NULL,lease_deadline=NULL",
        ),
    };
    let cancelled: Vec<String> = sqlx::query_scalar(&format!("UPDATE zuse_rust_task_command_execution e SET state='cancelled',error_code=$3,finished_at=$4,updated_at=$4 WHERE e.workspace_id=$1 AND e.{column}=$2 AND e.state='queued' AND EXISTS(SELECT 1 FROM zuse_rust_mailbox_commands c WHERE c.workspace_id=e.workspace_id AND c.command_id=e.command_id AND NOT c.ever_leased AND c.state IN ('accepted','waiting-for-runtime','blocked')) RETURNING command_id"))
        .bind(workspace).bind(value).bind(code).bind(now).fetch_all(&mut **tx).await?;
    for command in &cancelled {
        super::super::mailbox::change(tx, workspace, command, mailbox, now).await?;
        let of = trace::Of::Command(command);
        trace::note_tx(&mut **tx, workspace, of, Event::Cancelled, Some(code), now).await;
    }
    Ok(cancelled)
}

/// A message sealed as `command` that nobody can run any more: it failed
/// before its computer saw it.
pub(in crate::runtime) async fn unsendable_tx(
    tx: &mut Transaction<'_, Postgres>,
    workspace: &str,
    command: &str,
    code: &str,
    now: i64,
) -> Result<(), ApiError> {
    let failed = sqlx::query("UPDATE zuse_rust_task_command_execution SET state='failed',error_code=$3,notice_open=true,finished_at=$4,updated_at=$4 WHERE workspace_id=$1 AND command_id=$2 AND state='queued'")
        .bind(workspace).bind(command).bind(code).bind(now).execute(&mut **tx).await?;
    if failed.rows_affected() == 1 {
        let of = trace::Of::Command(command);
        trace::note_tx(&mut **tx, workspace, of, Event::Failed, Some(code), now).await;
    }
    super::super::mailbox::change(tx, workspace, command, "state='cancelled',category='command-input-unavailable',lease_token=NULL,lease_deadline=NULL", now).await
}

/// The computer's answer to one delivered command. Taking it is delivery, not
/// a start. A refusal is a definitive failure that keeps its reason; one that
/// is not a short code stays generic.
pub(in crate::runtime) async fn delivered_tx(
    conn: &mut sqlx::PgConnection,
    workspace: &str,
    ack: &RuntimeAcknowledgment,
    now: i64,
) -> Result<(), ApiError> {
    let (state, code) = match ack.state {
        AcknowledgmentState::Applied => {
            let delivered = sqlx::query("UPDATE zuse_rust_task_command_execution SET delivered_at=$4 WHERE workspace_id=$1 AND command_id=$2 AND fingerprint=$3 AND message_id IS NOT NULL AND delivered_at IS NULL")
                .bind(workspace).bind(&ack.command_id).bind(&ack.fingerprint).bind(now).execute(&mut *conn).await?;
            if delivered.rows_affected() == 1 {
                let of = trace::Of::Command(&ack.command_id);
                trace::note_tx(conn, workspace, of, Event::Delivered, None, now).await;
            }
            return Ok(());
        }
        AcknowledgmentState::Rejected => (
            "failed",
            ack.category
                .as_deref()
                .filter(|code| short_code(code))
                .unwrap_or("command-admission-rejected"),
        ),
        AcknowledgmentState::Expired => ("cancelled", "command-expired"),
        AcknowledgmentState::OutcomeUnknown => (
            "outcome-unknown",
            if ack.category.as_deref() == Some("runtime-process-lost-before-terminal-ack") {
                "runtime-process-lost"
            } else {
                "delivery-outcome-unknown"
            },
        ),
    };
    let ended = sqlx::query(&format!("UPDATE zuse_rust_task_command_execution SET state=$3,error_code=$4,unknown_reviewed=($3='outcome-unknown'),notice_open=(message_id IS NOT NULL AND $3 IN ('failed','outcome-unknown')),finished_at=$5,updated_at=$5 WHERE workspace_id=$1 AND command_id=$2 AND fingerprint=$6 AND state IN {OPEN}"))
        .bind(workspace).bind(&ack.command_id).bind(state).bind(code).bind(now).bind(&ack.fingerprint).execute(&mut *conn).await?;
    if ended.rows_affected() == 1 {
        let event = match state {
            "failed" => Event::Failed,
            "cancelled" => Event::Cancelled,
            _ => Event::Interrupted,
        };
        let of = trace::Of::Command(&ack.command_id);
        trace::note_tx(conn, workspace, of, event, Some(code), now).await;
    }
    Ok(())
}
/// A guest refusal reason the app may see: a short code, never free text.
fn short_code(code: &str) -> bool {
    (1..=128).contains(&code.len())
        && code
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

/// What the computer reported about a running attempt, already checked
/// against its generation, revision and allowed order.
pub(in crate::runtime) struct Reported<'a> {
    pub command: &'a str,
    pub state: wire::ExecutionState,
    pub revision: i64,
    pub digest: String,
    pub turn: Option<&'a str>,
    pub code: Option<&'a str>,
    /// Repeats that it waits for an answer: no activity.
    pub unchanged: bool,
    /// Whether the attempt has done anything yet; `None` from a computer
    /// that does not say.
    pub acted: Option<bool>,
}
/// Returns the stored word for the state. `acted` is "not yet" only from the
/// moment a runtime that vouches for it took the attempt
/// (`task_lease_dispatch_tx`), and goes from there to "yes" or "unknown"
/// (NULL): what an attempt did is not undone by a later report, and one
/// report that does not say leaves it unknown for good.
pub(in crate::runtime) async fn report_tx(
    conn: &mut sqlx::PgConnection,
    workspace: &str,
    report: Reported<'_>,
    now: i64,
) -> Result<&'static str, ApiError> {
    use wire::ExecutionState::*;
    trace::reported_tx(conn, workspace, &report, now).await;
    let state = match report.state {
        Queued => "queued",
        Starting => "starting",
        Running => "running",
        WaitingInput => "waiting-input",
        Completed => "completed",
        Cancelled => "cancelled",
        Failed => "failed",
        OutcomeUnknown => "outcome-unknown",
    };
    sqlx::query("UPDATE zuse_rust_task_command_execution SET state=$3,runtime_revision=$4,runtime_report_digest=$5,turn_id=$6,error_code=$7,updated_at=CASE WHEN $9 THEN updated_at ELSE $8 END,started_at=CASE WHEN $3 IN ('running','waiting-input') THEN COALESCE(started_at,$8) ELSE started_at END,finished_at=CASE WHEN $10 THEN $8 END,unknown_reviewed=unknown_reviewed OR $3='outcome-unknown',notice_open=(message_id IS NOT NULL AND $3 IN ('failed','outcome-unknown')),acted=(acted OR $11) WHERE workspace_id=$1 AND command_id=$2")
        .bind(workspace).bind(report.command).bind(state).bind(report.revision).bind(report.digest).bind(report.turn).bind(report.code)
        .bind(now).bind(report.unchanged).bind(report.state.terminal()).bind(report.acted).execute(conn).await?;
    Ok(state)
}

/// The same computer started again on the same disk and says itself what became
/// of each attempt it had not started, and of a turn that waits for a
/// person's answer: those are not over yet. One it leased but never answered
/// for is handed out again. The digest of its last report named the old
/// generation. A turn whose start the server took (`running`) is not kept:
/// no process carries a running turn across its own restart, and one that
/// had not launched yet must not launch now, so it stays the old start's and
/// ends with it ([`lost_tx`], `Lost::Replaced`), offered to the person again.
/// So does one that older software on this disk took (`acted` NULL): its agent
/// may have been at work before the server heard of a start.
pub(in crate::runtime) async fn restarted_tx(
    tx: &mut Transaction<'_, Postgres>,
    workspace: &str,
    generation: i64,
    disk: &str,
    now: i64,
) -> Result<(), ApiError> {
    let kept: Vec<String> = sqlx::query_scalar("UPDATE zuse_rust_task_command_execution SET runtime_generation=$2,runtime_report_digest=NULL,updated_at=$4 WHERE workspace_id=$1 AND runtime_generation<$2 AND storage_incarnation_id=$3 AND (state='waiting-input' OR (state IN ('queued','starting') AND acted IS NOT NULL)) RETURNING command_id")
        .bind(workspace).bind(generation).bind(disk).bind(now).fetch_all(&mut **tx).await?;
    let unanswered: Vec<String> = sqlx::query_scalar("SELECT command_id FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND command_id=ANY($2) AND state IN ('leased','lease-expired-awaiting-fence') AND runtime_generation<$3")
        .bind(workspace).bind(&kept).bind(generation).fetch_all(&mut **tx).await?;
    for command in &unanswered {
        super::super::mailbox::change(tx, workspace, command, "state='waiting-for-runtime',category='runtime-generation-fenced',lease_token=NULL,lease_deadline=NULL", now).await?;
        let of = trace::Of::Command(command);
        trace::note_tx(&mut **tx, workspace, of, Event::Redelivered, None, now).await;
    }
    // The ones it answered for are still its own.
    for command in kept.iter().filter(|kept| !unanswered.contains(kept)) {
        let (of, event) = (trace::Of::Command(command), Event::RuntimeRestarted);
        trace::note_tx(&mut **tx, workspace, of, event, None, now).await;
    }
    Ok(())
}

/// How the server learned, without a report, that an attempt is over.
pub(in crate::runtime) enum Lost<'a> {
    /// Another runtime generation or disk replaced the one it was sent to.
    Replaced { generation: i64, disk: &'a str },
    /// The computer's process is gone.
    ProcessGone,
    /// The computer was put to sleep by force and sleeps now: no turn works
    /// on it, and what it took and had not begun it does not have any more.
    /// A turn that waits for a person's answer sleeps with it.
    ForcedAsleep,
    /// A live turn stopped showing any progress.
    Stalled { command: &'a str },
}
/// Attempts that ended with their computer: `(command, conversation)`. The
/// first two may have done part of their work, so they are interrupted, which
/// is written as already reviewed: nothing in the conversation waits for a
/// person to look at it, on this server or an older one.
pub(in crate::runtime) async fn lost_tx(
    conn: &mut sqlx::PgConnection,
    workspace: &str,
    cause: Lost<'_>,
    now: i64,
) -> Result<Vec<(String, String)>, ApiError> {
    const INTERRUPTED: &str = "UPDATE zuse_rust_task_command_execution SET state='outcome-unknown',error_code=$3,unknown_reviewed=true,notice_open=true,finished_at=$2,updated_at=$2 WHERE workspace_id=$1 AND";
    const RETURNING: &str = "RETURNING command_id,session_id";
    let (event, code) = match cause {
        Lost::Replaced { .. } => (Event::Interrupted, "runtime-execution-replaced"),
        Lost::ProcessGone | Lost::ForcedAsleep => (Event::Interrupted, "runtime-process-lost"),
        Lost::Stalled { .. } => (Event::Failed, FailureClass::Stalled.as_str()),
    };
    let lost: Vec<(String, String)> = match cause {
        Lost::Replaced { generation, disk } => {
            sqlx::query_as(&format!("{INTERRUPTED} runtime_generation IS NOT NULL AND (runtime_generation<>$4 OR storage_incarnation_id<>$5) AND state IN {OPEN} {RETURNING}"))
                .bind(workspace).bind(now).bind("runtime-execution-replaced").bind(generation).bind(disk).fetch_all(&mut *conn).await?
        }
        Lost::ProcessGone => {
            sqlx::query_as(&format!("{INTERRUPTED} state IN ('starting','running','waiting-input') {RETURNING}"))
                .bind(workspace).bind(now).bind("runtime-process-lost").fetch_all(&mut *conn).await?
        }
        // A message the computer took and had not begun is over with it too,
        // whether or not it ever answered for it (the end of a lease ends
        // nothing by itself): nothing else takes it back from a computer
        // that sleeps.
        Lost::ForcedAsleep => {
            sqlx::query_as(&format!("{INTERRUPTED} (state IN ('starting','running') OR (state='queued' AND runtime_generation IS NOT NULL)) {RETURNING}"))
                .bind(workspace).bind(now).bind("runtime-process-lost").fetch_all(&mut *conn).await?
        }
        Lost::Stalled { command } => {
            sqlx::query_as(&format!("UPDATE zuse_rust_task_command_execution SET state='failed',error_code=$4,notice_open=(message_id IS NOT NULL),finished_at=$2,updated_at=$2 WHERE workspace_id=$1 AND command_id=$3 AND state IN ('starting','running') {RETURNING}"))
                .bind(workspace).bind(now).bind(command).bind(FailureClass::Stalled.as_str()).fetch_all(&mut *conn).await?
        }
    };
    for (command, _) in &lost {
        let of = trace::Of::Command(command);
        trace::note_tx(conn, workspace, of, event, Some(code), now).await;
    }
    Ok(lost)
}

/// Why the messages of a deleted computer ended.
pub(in crate::runtime) const DELETED: &str = "computer-deleted";
/// The computer is being deleted with its conversations: every message that
/// is not over ends with it, waiting or running. The rows go when the deletion
/// is done; each message's timeline stays, and this is its end. One moving to
/// another computer goes on there. Returns the commands of those that were
/// sent, and the queue ids of those that waited.
pub(in crate::runtime) async fn deleted_tx(
    conn: &mut sqlx::PgConnection,
    workspace: &str,
    now: i64,
) -> Result<(Vec<String>, Vec<String>), ApiError> {
    let commands: Vec<String> = sqlx::query_scalar(&format!("UPDATE zuse_rust_task_command_execution SET state='cancelled',error_code=$3,finished_at=$2,updated_at=$2 WHERE workspace_id=$1 AND state IN {OPEN} RETURNING command_id"))
        .bind(workspace).bind(now).bind(DELETED).fetch_all(&mut *conn).await?;
    let waiting: Vec<(String, String)> = sqlx::query_as("UPDATE zuse_rust_task_command_queue SET state='deleted',cancelled_at=$2,held_reason=NULL,revision=revision+1,updated_at=$2 WHERE workspace_id=$1 AND state='queued' RETURNING session_id,queue_id")
        .bind(workspace).bind(now).fetch_all(&mut *conn).await?;
    let ended = commands.iter().map(|command| trace::Of::Command(command));
    let ended = ended.chain(
        waiting
            .iter()
            .map(|(session, queue)| trace::Of::Queued { session, queue }),
    );
    for of in ended {
        trace::note_tx(conn, workspace, of, Event::Cancelled, Some(DELETED), now).await;
    }
    let waiting = waiting.into_iter().map(|(_, queue)| queue).collect();
    Ok((commands, waiting))
}

/// A Stop ends the attempt `command`, which no computer ever had: it never
/// reaches one. False when a computer may have it.
pub(in crate::runtime) async fn stopped_unsent_tx(
    tx: &mut Transaction<'_, Postgres>,
    workspace: &str,
    command: &str,
    now: i64,
) -> Result<bool, ApiError> {
    let ended = sqlx::query(&format!("{STOPS} WHERE e.workspace_id=$1 AND e.command_id=$2 AND e.state='queued' AND NOT EXISTS(SELECT 1 FROM zuse_rust_mailbox_commands c WHERE c.workspace_id=e.workspace_id AND c.command_id=e.command_id AND (c.ever_leased OR c.state NOT IN ('accepted','waiting-for-runtime','blocked')))"))
        .bind(workspace).bind(command).bind(STOPPED).bind(now).execute(&mut **tx).await?;
    if ended.rows_affected() != 1 {
        return Ok(false);
    }
    super::super::mailbox::change(tx, workspace, command, "state='cancelled',category='cancelled-before-dispatch',lease_token=NULL,lease_deadline=NULL", now).await?;
    let of = trace::Of::Command(command);
    trace::note_tx(
        &mut **tx,
        workspace,
        of,
        Event::Interrupted,
        Some(STOPPED),
        now,
    )
    .await;
    Ok(true)
}

/// End what a Stop dropped ([`DROPPED`]) in one conversation. Should the
/// computer start one of them after all, its report counts
/// (`task_commands/progress.rs`).
pub(in crate::runtime) async fn dropped_tx(
    conn: &mut sqlx::PgConnection,
    workspace: &str,
    session: &str,
    now: i64,
) -> Result<Vec<String>, ApiError> {
    let dropped: Vec<String> = sqlx::query_scalar(&format!("{STOPS} FROM zuse_rust_mailbox_commands c WHERE e.workspace_id=$1 AND e.session_id=$2 AND c.workspace_id=e.workspace_id AND c.command_id=e.command_id AND {} RETURNING e.command_id", *DROPPED))
        .bind(workspace).bind(session).bind(STOPPED).bind(now).fetch_all(&mut *conn).await?;
    for command in &dropped {
        let of = trace::Of::Command(command);
        trace::note_tx(conn, workspace, of, Event::Interrupted, Some(STOPPED), now).await;
    }
    Ok(dropped)
}

/// What was sent into the turn and no computer has yet is taken back: it waits
/// again, before what was sent after it, to join a turn that can still read
/// it. Its command is cancelled, and never reaches a computer. For a Stop, and
/// when a message sent before it runs again (`retry.rs`, `ended_tx`).
pub(in crate::runtime) async fn taken_back_tx(
    tx: &mut Transaction<'_, Postgres>,
    workspace: &str,
    session: &str,
    now: i64,
) -> Result<bool, ApiError> {
    let mut back: Vec<(i64, String, String)> = sqlx::query_as(&format!("UPDATE zuse_rust_task_command_execution e SET state='cancelled',error_code=$3,message_id=NULL,finished_at=$4,updated_at=$4 FROM zuse_rust_mailbox_commands c,zuse_rust_task_command_queue q WHERE e.workspace_id=$1 AND e.session_id=$2 AND e.state='queued' AND c.workspace_id=e.workspace_id AND c.command_id=e.command_id AND {JOINS} AND NOT c.ever_leased AND c.state IN ('accepted','waiting-for-runtime','blocked') AND q.workspace_id=e.workspace_id AND q.session_id=e.session_id AND q.state='claimed' AND q.claimed_command_id=e.command_id RETURNING c.workspace_sequence::bigint,q.message_id,e.command_id"))
        .bind(workspace).bind(session).bind(UNSENT).bind(now).fetch_all(&mut **tx).await?;
    back.sort();
    for (_, message, command) in &back {
        super::super::mailbox::change(tx, workspace, command, "state='cancelled',category='cancelled-before-dispatch',lease_token=NULL,lease_deadline=NULL", now).await?;
        sqlx::query("UPDATE zuse_rust_task_command_queue SET state='queued',claimed_command_id=NULL,attempt=attempt+1,joins_turn=true,retry_cause=COALESCE(retry_cause,$4),wake_attempts=0,wake_next_at=NULL,revision=revision+1,held_reason=NULL,updated_at=$5 WHERE workspace_id=$1 AND session_id=$2 AND message_id=$3")
            .bind(workspace).bind(session).bind(message).bind(UNSENT).bind(now).execute(&mut **tx).await?;
        ahead_tx(tx, workspace, session, message).await?;
        let of = trace::Of::Message { session, message };
        trace::note_tx(&mut **tx, workspace, of, Event::Held, Some(UNSENT), now).await;
    }
    Ok(!back.is_empty())
}

/// The computer started a message that a Stop had ended here, although a
/// person had asked for it again since: the start it reports is the one, and
/// the next attempt, which no computer has, is taken back. False when a
/// computer has that one already, or the message was removed.
pub(in crate::runtime) async fn started_after_all_tx(
    tx: &mut Transaction<'_, Postgres>,
    workspace: &str,
    session: &str,
    message: &str,
    command: &str,
    now: i64,
) -> Result<bool, ApiError> {
    let next: Option<String> = sqlx::query_scalar("UPDATE zuse_rust_task_command_execution e SET state='cancelled',error_code='cancelled-before-dispatch',message_id=NULL,finished_at=$4,updated_at=$4 FROM zuse_rust_mailbox_commands c,zuse_rust_task_command_queue q WHERE e.workspace_id=$1 AND e.session_id=$2 AND e.state='queued' AND c.workspace_id=e.workspace_id AND c.command_id=e.command_id AND NOT c.ever_leased AND c.state IN ('accepted','waiting-for-runtime','blocked') AND q.workspace_id=e.workspace_id AND q.session_id=e.session_id AND q.message_id=$3 AND q.state='claimed' AND q.claimed_command_id=e.command_id RETURNING e.command_id")
        .bind(workspace).bind(session).bind(message).bind(now).fetch_optional(&mut **tx).await?;
    if let Some(next) = &next {
        super::super::mailbox::change(tx, workspace, next, "state='cancelled',category='cancelled-before-dispatch',lease_token=NULL,lease_deadline=NULL", now).await?;
    }
    let its_own = sqlx::query("UPDATE zuse_rust_task_command_queue SET state='claimed',claimed_command_id=$4,held_reason=NULL,edit_lease_hash=NULL,edit_actor_id=NULL,edit_device_id=NULL,edit_instance_id=NULL,edit_expires_at=NULL,updated_at=$6 WHERE workspace_id=$1 AND session_id=$2 AND message_id=$3 AND (state='queued' OR (state='claimed' AND claimed_command_id=$5))")
        .bind(workspace).bind(session).bind(message).bind(command).bind(&next).bind(now).execute(&mut **tx).await?;
    if its_own.rows_affected() != 1 {
        return Ok(false);
    }
    sqlx::query("UPDATE zuse_rust_task_command_execution SET message_id=$3 WHERE workspace_id=$1 AND command_id=$2")
        .bind(workspace).bind(command).bind(message).execute(&mut **tx).await?;
    Ok(true)
}

/// End what nobody ran since `before` in one conversation
/// (`task_commands/leftovers.rs`): what no computer ever had fails as not
/// started, anything else is interrupted as lost, and a control is cancelled.
/// It ended when it was last heard of, so no list shows it as new.
pub(in crate::runtime) async fn too_old_tx(
    tx: &mut Transaction<'_, Postgres>,
    workspace: &str,
    session: &str,
    before: i64,
    now: i64,
) -> Result<Vec<String>, ApiError> {
    let old = format!(
        "e.workspace_id=$1 AND e.session_id=$2 AND ((e.state='queued' AND e.created_at<$3) OR (e.state IN ('starting','running') AND e.updated_at<$3)) AND {}",
        super::super::task_commands::leftovers::OLD_ATTEMPT
    );
    const LEASED: &str = "EXISTS(SELECT 1 FROM zuse_rust_mailbox_commands c WHERE c.workspace_id=e.workspace_id AND c.command_id=e.command_id AND c.ever_leased)";
    let controls: Vec<String> = sqlx::query_scalar(&format!("UPDATE zuse_rust_task_command_execution e SET state='cancelled',error_code='command-expired',finished_at=GREATEST(e.created_at,e.updated_at),updated_at=$4 WHERE {old} AND e.message_id IS NULL RETURNING e.command_id"))
        .bind(workspace).bind(session).bind(before).bind(now).fetch_all(&mut **tx).await?;
    let lost: Vec<String> = sqlx::query_scalar(&format!("UPDATE zuse_rust_task_command_execution e SET state='outcome-unknown',error_code='runtime-process-lost',unknown_reviewed=true,notice_open=true,finished_at=GREATEST(e.created_at,e.updated_at),updated_at=$4 WHERE {old} AND (e.state<>'queued' OR {LEASED}) RETURNING e.command_id"))
        .bind(workspace).bind(session).bind(before).bind(now).fetch_all(&mut **tx).await?;
    let never: Vec<String> = sqlx::query_scalar(&format!("UPDATE zuse_rust_task_command_execution e SET state='failed',error_code='not_started',notice_open=true,finished_at=GREATEST(e.created_at,e.updated_at),updated_at=$4 WHERE {old} RETURNING e.command_id"))
        .bind(workspace).bind(session).bind(before).bind(now).fetch_all(&mut **tx).await?;
    let mut ended = vec![];
    for (commands, event, code) in [
        (controls, Event::Cancelled, "command-expired"),
        (lost, Event::Interrupted, "runtime-process-lost"),
        (never, Event::Failed, "not_started"),
    ] {
        for command in commands {
            let of = trace::Of::Command(&command);
            trace::note_tx(&mut **tx, workspace, of, event, Some(code), now).await;
            ended.push(command);
        }
    }
    // What a computer had keeps the truth about its delivery; what none had
    // reaches none.
    sqlx::query("UPDATE zuse_rust_mailbox_commands SET state=CASE WHEN ever_leased THEN 'outcome-unknown' ELSE 'cancelled' END,category='command-expired',lease_token=NULL,lease_deadline=NULL,updated_at=$3 WHERE workspace_id=$1 AND command_id=ANY($2) AND state NOT IN ('applied','rejected','expired','cancelled','outcome-unknown')")
        .bind(workspace).bind(&ended).bind(now).execute(&mut **tx).await?;
    Ok(ended)
}

/// Someone dismissed a failed or interrupted message. Repeating it, or
/// naming one that needs nothing, changes nothing. False when the
/// conversation has no such command.
pub(in crate::runtime) async fn dismiss_tx(
    conn: &mut sqlx::PgConnection,
    workspace: &str,
    session: &str,
    command: &str,
    now: i64,
) -> Result<bool, ApiError> {
    let dismissed = sqlx::query("UPDATE zuse_rust_task_command_execution SET unknown_reviewed=(unknown_reviewed OR state<>'failed'),notice_open=false,updated_at=$4 WHERE workspace_id=$1 AND session_id=$2 AND command_id=$3 AND state IN ('failed','outcome-unknown') AND (notice_open OR (state='outcome-unknown' AND NOT unknown_reviewed))")
        .bind(workspace).bind(session).bind(command).bind(now).execute(&mut *conn).await?;
    if dismissed.rows_affected() == 1 {
        let of = trace::Of::Command(command);
        trace::note_tx(conn, workspace, of, Event::Dismissed, None, now).await;
    }
    Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND session_id=$2 AND command_id=$3)")
        .bind(workspace).bind(session).bind(command).fetch_one(conn).await?)
}

/// Try a failed or interrupted message again: it waits once more, under the
/// same id, as the next attempt. It was sent before everything that has not
/// been sent yet, so it goes ahead of that (I5), behind only the messages
/// sent before it that wait to run again themselves. The ended attempt keeps its
/// own row (its text is sealed with its command, and it carries the running
/// time) and lets go of the message id. False when the message has not failed.
pub(in crate::runtime) async fn retry_tx(
    conn: &mut sqlx::PgConnection,
    workspace: &str,
    session: &str,
    message: &str,
    now: i64,
) -> Result<bool, ApiError> {
    let ended: Option<(String, Option<String>)> = sqlx::query_as("UPDATE zuse_rust_task_command_execution e SET message_id=NULL,notice_open=false FROM zuse_rust_task_command_queue q WHERE q.workspace_id=$1 AND q.session_id=$2 AND q.message_id=$3 AND q.state='claimed' AND e.workspace_id=q.workspace_id AND e.command_id=q.claimed_command_id AND e.state IN ('failed','outcome-unknown') RETURNING e.command_id,e.error_code")
        .bind(workspace).bind(session).bind(message).fetch_optional(&mut *conn).await?;
    let Some((command, cause)) = ended else {
        return Ok(false);
    };
    let cause = cause.unwrap_or_else(|| "unknown".into());
    let again = sqlx::query("UPDATE zuse_rust_task_command_queue SET state='queued',claimed_command_id=NULL,attempt=attempt+1,retry_cause=$5,wake_attempts=0,wake_next_at=NULL,revision=revision+1,held_reason=NULL,updated_at=$6 WHERE workspace_id=$1 AND session_id=$2 AND message_id=$3 AND claimed_command_id=$4")
        .bind(workspace).bind(session).bind(message).bind(command).bind(&cause).bind(now).execute(&mut *conn).await?;
    if again.rows_affected() != 1 {
        return Ok(false);
    }
    ahead_tx(conn, workspace, session, message).await?;
    let of = trace::Of::Message { session, message };
    trace::note_tx(conn, workspace, of, Event::Retried, Some(&cause), now).await;
    Ok(true)
}
/// A message that waits once more goes ahead of everything not sent yet,
/// behind only the ones sent before it that wait once more themselves.
async fn ahead_tx(
    conn: &mut sqlx::PgConnection,
    workspace: &str,
    session: &str,
    message: &str,
) -> Result<(), ApiError> {
    sqlx::query("WITH place AS (SELECT COALESCE(MAX(o.position)+1,0) AS at FROM zuse_rust_task_command_queue me LEFT JOIN zuse_rust_task_command_queue o ON o.workspace_id=me.workspace_id AND o.session_id=me.session_id AND o.state='queued' AND o.message_id<>me.message_id AND o.retry_cause IS NOT NULL AND o.created_at<=me.created_at WHERE me.workspace_id=$1 AND me.session_id=$2 AND me.message_id=$3) UPDATE zuse_rust_task_command_queue q SET position=CASE WHEN q.message_id=$3 THEN place.at ELSE q.position+1 END FROM place WHERE q.workspace_id=$1 AND q.session_id=$2 AND q.state='queued' AND (q.message_id=$3 OR q.position>=place.at)")
        .bind(workspace).bind(session).bind(message).execute(&mut *conn).await?;
    Ok(())
}

/// A conversation moving to another computer takes its waiting messages along.
pub(in crate::runtime) async fn carry_tx(
    conn: &mut sqlx::PgConnection,
    workspace: &str,
    session: &str,
    handoff: &str,
    now: i64,
) -> Result<(), ApiError> {
    let carried: Vec<String> = sqlx::query_scalar("UPDATE zuse_rust_task_command_queue SET state='carried',carried_handoff_id=$3,revision=revision+1,updated_at=$4 WHERE workspace_id=$1 AND session_id=$2 AND state='queued' RETURNING message_id")
        .bind(workspace).bind(session).bind(handoff).bind(now).fetch_all(&mut *conn).await?;
    for message in &carried {
        let of = trace::Of::Message { session, message };
        trace::note_tx(conn, workspace, of, Event::Held, Some(MOVING), now).await;
    }
    Ok(())
}
/// The move failed: they wait here again, at their old positions.
pub(in crate::runtime) async fn carried_back_tx(
    conn: &mut sqlx::PgConnection,
    workspace: &str,
    session: &str,
    handoff: &str,
    now: i64,
) -> Result<u64, ApiError> {
    let back: Vec<String> = sqlx::query_scalar("UPDATE zuse_rust_task_command_queue SET state='queued',carried_handoff_id=NULL,revision=revision+1,updated_at=$4 WHERE workspace_id=$1 AND session_id=$2 AND carried_handoff_id=$3 AND state='carried' RETURNING message_id")
        .bind(workspace).bind(session).bind(handoff).bind(now).fetch_all(&mut *conn).await?;
    for message in &back {
        let of = trace::Of::Message { session, message };
        trace::note_tx(conn, workspace, of, Event::Released, None, now).await;
    }
    Ok(back.len() as u64)
}
/// The move finished: the destination has them now.
pub(in crate::runtime) async fn carried_away_tx(
    conn: &mut sqlx::PgConnection,
    workspace: &str,
    session: &str,
    handoff: &str,
    now: i64,
) -> Result<Vec<String>, ApiError> {
    Ok(sqlx::query_scalar("UPDATE zuse_rust_task_command_queue SET state='deleted',revision=revision+1,updated_at=$4 WHERE workspace_id=$1 AND session_id=$2 AND carried_handoff_id=$3 AND state='carried' RETURNING queue_id")
        .bind(workspace).bind(session).bind(handoff).bind(now).fetch_all(conn).await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_reason_is_a_short_code_never_free_text() {
        assert!(short_code("cloud_task_model_not_installed"));
        for text in ["", "The model said no", "Token=abc"] {
            assert!(!short_code(text));
        }
    }
}
