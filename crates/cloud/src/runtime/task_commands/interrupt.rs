//! Stop binds an already admitted Run while holding the same workspace lock as
//! runtime leasing. It cannot cancel future queue rows or a later native turn.
//!
//! A Stop's `messageId` is the message it was pressed for. When this
//! conversation has that message the Stop is for it and no other, however late
//! it arrives. An id it does not know (an app that makes one up) is a Stop of
//! whatever runs.
use super::*;
// Live message-bearing Steer inference uses the control transport lane;
// its lifetime, rather than its delivery ACK, governs conversation controls.
pub(super) struct BoundInterrupt {
    pub command_id: String,
    pub message_id: String,
    pub cancelled_before_dispatch: bool,
}
pub(super) enum Stops {
    This(BoundInterrupt),
    /// Nothing runs: the queue is paused all the same.
    Nothing,
    /// A message that waited is cancelled, and the queue is paused. What runs
    /// goes on, with what was sent into it.
    Waiting,
    /// The message it names is over: it changes nothing.
    Over,
}
impl RuntimeControl {
    pub(super) async fn bind_task_interrupt_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        access: &Access,
        session: &str,
        named: Option<&str>,
        based_on: Option<&zuse_protocol::session_commands::CommandBasedOn>,
        now: i64,
    ) -> Result<Stops, ApiError> {
        let id = required(row, "workspace_id")?;
        if let Some(message) = named
            && self
                .cancel_waiting_tx(tx, row, access, session, message, now)
                .await?
        {
            return Ok(Stops::Waiting);
        }
        // Its latest attempt; none for one that never got that far.
        let named: Option<Option<String>> = match named {
            Some(message) => sqlx::query_scalar("SELECT command_id FROM (SELECT q.claimed_command_id AS command_id,1 AS place,q.created_at FROM zuse_rust_task_command_queue q WHERE q.workspace_id=$1 AND q.session_id=$2 AND q.message_id=$3 UNION ALL SELECT e.command_id,2,e.created_at FROM zuse_rust_task_command_execution e WHERE e.workspace_id=$1 AND e.session_id=$2 AND e.message_id=$3) named ORDER BY place,created_at DESC LIMIT 1")
                .bind(id).bind(session).bind(message).fetch_optional(&mut **tx).await?,
            None => None,
        };
        let named = match named {
            Some(None) => return Ok(Stops::Over),
            Some(Some(command)) => Some(command),
            None => None,
        };
        let turn = based_on
            .filter(|_| named.is_none())
            .and_then(|b| b.turn_id.as_deref());
        let target:Option<Value>=sqlx::query_scalar("SELECT to_jsonb(e)||jsonb_build_object('ever_leased',c.ever_leased,'delivery_state',c.state) FROM zuse_rust_task_command_execution e JOIN zuse_rust_mailbox_commands c USING(workspace_id,command_id) WHERE e.workspace_id=$1 AND e.session_id=$2 AND (c.lane=$4 OR (c.lane='task-control:'||e.session_id AND c.envelope->>'kind'='zuse.session.steer' AND e.message_id IS NOT NULL AND ($5::text IS NOT NULL OR e.state IN ('starting','running','waiting-input')))) AND ($5::text IS NULL OR e.command_id=$5) AND e.state IN ('queued','starting','running','waiting-input') AND ($3::text IS NULL OR e.turn_id=$3) ORDER BY CASE WHEN c.ever_leased OR e.state IN ('starting','running','waiting-input') THEN 0 ELSE 1 END,e.priority DESC,c.workspace_sequence LIMIT 1 FOR UPDATE OF e,c")
            .bind(id).bind(session).bind(turn).bind(format!("task-execution:{session}")).bind(&named).fetch_optional(&mut **tx).await?;
        let Some(target) = target else {
            if turn.is_some() {
                return Err(error("cloud_task_interrupt_target_changed"));
            }
            return Ok(if named.is_some() {
                Stops::Over
            } else {
                Stops::Nothing
            });
        };
        let command = required(&target, "command_id")?.to_owned();
        let message = required(&target, "message_id")?.to_owned();
        let prelease = target["ever_leased"] == false
            && target["state"] == "queued"
            && matches!(
                target["delivery_state"].as_str(),
                Some("accepted" | "waiting-for-runtime" | "blocked")
            );
        if prelease {
            // The workspace lock excludes the real runtime lease transaction;
            // both receipts are compared as a final proof that effects never began.
            let stopped = transitions::Unsent::Stopped { command: &command };
            let ended = transitions::cancel_tx(tx, id, stopped, now).await?;
            if ended.is_empty() {
                return Err(error("cloud_task_interrupt_target_changed"));
            }
            self.ended_tx(tx, row, &ended, now).await?;
        }
        Ok(Stops::This(BoundInterrupt {
            command_id: command,
            message_id: message,
            cancelled_before_dispatch: prelease,
        }))
    }
}
