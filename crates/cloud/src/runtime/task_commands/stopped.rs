//! A message that a person's Stop ends before its turn started is stopped,
//! with Retry: always, also the one the Stop was pressed for, because no
//! transcript has its text. One that no computer had ends at once.
//!
//! A computer up to 0.29.4 drops what it had and had not started without a
//! word, so the server ends that on what it is told: the Stop is done and the
//! turn is over ([`transitions::DROPPED`]). No timer.
//!
//! Such a computer still runs a message that reached its agent after the Stop
//! had begun there, and says so only when it starts. That start counts.
use super::*;
use transitions::{AIMED, DROPPED, STOPPED};

/// Conversations looked at in one round.
const BATCH: i64 = 64;

/// This attempt was ended by [`RuntimeControl::settle_stopped_tx`], or as the
/// computer's own word for the same.
pub(super) fn ended_here(attempt: &Value) -> bool {
    attempt["state"] == "outcome-unknown"
        && attempt["error_code"] == STOPPED
        && attempt["started_at"].is_null()
}

impl RuntimeControl {
    /// A Stop pressed for a message that still waits ends it where it stands.
    /// False for any other message.
    pub(super) async fn stop_waiting_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        session: &str,
        message: &str,
        now: i64,
    ) -> Result<bool, ApiError> {
        let id = required(row, "workspace_id")?;
        // A released app may be editing it. The Stop wins: that app's finish
        // is refused by the lease it no longer has.
        let waits: Option<Value> = sqlx::query_scalar("UPDATE zuse_rust_task_command_queue q SET edit_lease_hash=NULL,edit_actor_id=NULL,edit_device_id=NULL,edit_instance_id=NULL,edit_expires_at=NULL WHERE workspace_id=$1 AND session_id=$2 AND message_id=$3 AND state='queued' RETURNING to_jsonb(q)")
            .bind(id).bind(session).bind(message).fetch_optional(&mut **tx).await?;
        let Some(waits) = waits else {
            return Ok(false);
        };
        let command = self.never_sent_tx(tx, row, session, &waits, now).await?;
        self.stop_unsent_tx(tx, row, &command, now).await?;
        Ok(true)
    }
    /// The same for one sealed as `command` that no computer has leased.
    pub(super) async fn stop_unsent_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        command: &str,
        now: i64,
    ) -> Result<(), ApiError> {
        let id = required(row, "workspace_id")?;
        if !transitions::stopped_unsent_tx(tx, id, command, now).await? {
            return Err(error("cloud_task_interrupt_target_changed"));
        }
        self.ended_tx(tx, row, &[command.to_owned()], now).await
    }
    /// What a reported end is. A computer may say itself, as `Cancelled`, that
    /// a Stop ended a message before it started. That reads the same whoever
    /// says it first.
    pub(super) async fn settled_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        attempt: &Value,
        state: wire::ExecutionState,
        code: Option<String>,
    ) -> Result<(wire::ExecutionState, Option<String>), ApiError> {
        if state != wire::ExecutionState::Cancelled
            || !attempt["started_at"].is_null()
            || attempt["message_id"].is_null()
        {
            return Ok((state, code));
        }
        let stopped: bool = sqlx::query_scalar(&format!("SELECT EXISTS(SELECT 1 FROM zuse_rust_mailbox_commands s WHERE s.workspace_id=e.workspace_id AND s.lane='task-control:'||e.session_id AND s.accepted_at>=e.created_at AND {AIMED}) FROM zuse_rust_task_command_execution e WHERE e.workspace_id=$1 AND e.command_id=$2"))
            .bind(required(attempt, "workspace_id")?).bind(required(attempt, "command_id")?).fetch_one(&mut **tx).await?;
        Ok(if stopped {
            (wire::ExecutionState::OutcomeUnknown, Some(STOPPED.into()))
        } else {
            (state, code)
        })
    }
    /// Whether the conversation's turn is being stopped: a Stop for it is on
    /// its way, or done with the turn's end still to be told.
    pub(in crate::runtime) async fn turn_stops_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        workspace: &str,
        session: &str,
    ) -> Result<bool, ApiError> {
        Ok(sqlx::query_scalar(&format!("SELECT EXISTS(SELECT 1 FROM zuse_rust_task_command_execution se JOIN zuse_rust_mailbox_commands s ON s.workspace_id=se.workspace_id AND s.command_id=se.command_id WHERE se.workspace_id=$1 AND se.session_id=$2 AND {AIMED} AND (se.state IN ('queued','starting','running') OR (se.state='completed' AND EXISTS(SELECT 1 FROM zuse_rust_task_command_actions a JOIN zuse_rust_task_command_execution t ON t.workspace_id=a.workspace_id AND t.command_id=a.acceptance->>'interruptCommandId' WHERE a.workspace_id=s.workspace_id AND a.command_id=s.command_id AND t.state IN ('running','waiting-input')))))"))
            .bind(workspace).bind(session).fetch_one(&mut **tx).await?)
    }

    /// End what a Stop dropped in this conversation, and let it go on. Returns
    /// how many messages, and the files to delete after the commit.
    pub(super) async fn settle_stopped_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        session: &str,
        now: i64,
    ) -> Result<(usize, Vec<String>), ApiError> {
        let id = required(row, "workspace_id")?;
        let dropped = transitions::dropped_tx(&mut **tx, id, session, now).await?;
        let mut release = vec![];
        if dropped.is_empty() {
            return Ok((0, release));
        }
        for command in &dropped {
            release.extend(self.settle_command_assets_tx(tx, id, command, now).await?);
        }
        self.ended_tx(tx, row, &dropped, now).await?;
        sqlx::query("INSERT INTO zuse_rust_account_event_outbox(owner_id,kind,resource_id,workspace_id,payload,created_at) VALUES($1,'task-command-progress',$2,$3,'{\"commandAdmissionVersion\":2}'::jsonb,$4)")
            .bind(required(row, "account_id")?).bind(session).bind(id).bind(now).execute(&mut **tx).await?;
        super::super::mailbox::lane_freed_tx(tx, id, session).await?;
        self.enqueue_task_drain_tx(tx, row, session, now).await?;
        Ok((dropped.len(), release))
    }

    /// The same for every conversation that no report will come for: one that
    /// an earlier server left standing still. Returns how many messages ended.
    pub(in crate::runtime) async fn free_stopped_chats_once(
        &self,
        now: i64,
    ) -> Result<usize, ApiError> {
        let standing: Vec<(String, String)> = sqlx::query_as(&format!("SELECT DISTINCT e.workspace_id,e.session_id FROM zuse_rust_task_command_execution e JOIN zuse_rust_mailbox_commands c ON c.workspace_id=e.workspace_id AND c.command_id=e.command_id WHERE {} LIMIT {BATCH}", *DROPPED))
            .fetch_all(&self.pool).await?;
        let mut ended = 0;
        for (id, session) in standing {
            match self.free_stopped_chat(&id, &session, now).await {
                Ok(messages) => ended += messages,
                Err(error) => {
                    tracing::warn!(workspace = %id, code = error.code, "Stopped conversation not freed yet")
                }
            }
        }
        if ended > 0 {
            self.notify_task_drain();
        }
        Ok(ended)
    }
    async fn free_stopped_chat(
        &self,
        id: &str,
        session: &str,
        now: i64,
    ) -> Result<usize, ApiError> {
        let mut tx = self.pool.begin().await?;
        let (row, _, _) = locked_workspace_with(&mut tx, id, WorkspaceLock::Command).await?;
        let (ended, release) = self.settle_stopped_tx(&mut tx, &row, session, now).await?;
        tx.commit().await?;
        if ended > 0 {
            tracing::info!(workspace = %id, messages = ended, "Conversation freed: a Stop had left messages standing");
        }
        if !release.is_empty()
            && let Err(error) = self.release_assets(id, &release, now).await
        {
            tracing::warn!(code = error.code, "Attachment object release deferred");
        }
        Ok(ended)
    }

    /// Whether the computer's report about an attempt this server ended
    /// ([`ended_here`]) counts. Not when a person asked for the message again
    /// and a computer has that attempt: then that one is the message. Nor when
    /// they did and the report is no start: what they asked for goes on.
    pub(super) async fn counts_after_all_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        attempt: &Value,
        reported: wire::ExecutionState,
        now: i64,
    ) -> Result<bool, ApiError> {
        use wire::ExecutionState::{Completed, Running, WaitingInput};
        if attempt["message_id"].is_string() {
            return Ok(true);
        }
        if !matches!(reported, Running | WaitingInput | Completed) {
            return Ok(false);
        }
        let id = required(row, "workspace_id")?;
        let session = required(attempt, "session_id")?;
        let command = required(attempt, "command_id")?;
        // It let go of its message when it was asked for again; its own text
        // still names it, by the id the computer knows.
        let sealed: String = sqlx::query_scalar("SELECT presentation_ciphertext FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND command_id=$2")
            .bind(id).bind(command).fetch_one(&mut **tx).await?;
        let shown: Value = self
            .master
            .open_api(
                &context(
                    required(row, "account_id")?,
                    id,
                    session,
                    "presentation",
                    command,
                ),
                &sealed,
            )
            .ok()
            .and_then(|text| serde_json::from_slice(&text).ok())
            .unwrap_or_default();
        let again: Vec<(String, i32)> = sqlx::query_as("SELECT message_id,attempt FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND session_id=$2 AND state IN ('queued','claimed') AND attempt>1 AND retry_cause=$3")
            .bind(id).bind(session).bind(STOPPED).fetch_all(&mut **tx).await?;
        let message = again.into_iter().find(|(message, next)| {
            shown["messageId"] == message.as_str()
                || shown["messageId"]
                    == super::super::messages::attempt_id(message, i64::from(*next) - 1)
        });
        let Some((message, _)) = message else {
            return Ok(false);
        };
        transitions::started_after_all_tx(tx, id, session, &message, command, now).await
    }
}
