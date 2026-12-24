//! A message nobody ran for a week is not sent any more. Its computer never
//! came for it, or never said another word about it, and the person has long
//! gone on: it must not start a computer or an agent out of nowhere, nor keep
//! its conversation from taking a new message. It ends where it stands, with
//! Retry: "not started" when no computer ever had it, "lost" when one did.
//!
//! Only what a server up to 0.29.4 took: it could leave such rows standing for
//! good. What this server takes waits as long as its person lets it. Which one
//! took a message shows in its `origin`, that older ones never wrote. A turn
//! that waits for a person's answer is not left over either.
//!
//! Those servers could also lose the job that sends a waiting message
//! (`messages/promote.rs`, `look_at_sealed`): the message then waited for
//! good, and would run whenever the next one was sent. Without its job a
//! message that is new gets one; an older one ends as not started.
use super::*;

/// As long as the files of a message that was never sent are kept
/// (`assets::release`).
pub(in crate::runtime) const TOO_OLD_MS: i64 = 7 * 86_400_000;
const BATCH: i64 = 64;
/// A message that could not be sent for this long is not sent any more: the
/// person has seen it stand still. The three wakes of a computer take as long.
pub(in crate::runtime) const GIVES_UP_MS: i64 = 10 * 60_000;
/// The message `q` waits, and nothing is going to look at it.
const FORGOTTEN: &str = "q.state='queued' AND NOT EXISTS(SELECT 1 FROM zuse_rust_task_command_drains d WHERE d.workspace_id=q.workspace_id AND d.session_id=q.session_id)";
/// A person holds the message `q` back: they paused the queue, or have the
/// message open to edit it. It waits for them, however long that takes.
pub(in crate::runtime) const PERSON_HOLDS: &str = "(q.edit_lease_hash IS NOT NULL OR EXISTS(SELECT 1 FROM zuse_rust_task_command_sessions s WHERE s.workspace_id=q.workspace_id AND s.session_id=q.session_id AND s.queue_paused))";
/// The attempt `e` carries no message this server took.
pub(in crate::runtime) const OLD_ATTEMPT: &str = "NOT EXISTS(SELECT 1 FROM zuse_rust_task_command_queue m WHERE m.workspace_id=e.workspace_id AND m.session_id=e.session_id AND m.message_id=e.message_id AND m.origin IS NOT NULL)";
/// The message `q` waits, and this server did not take it.
pub(in crate::runtime) const OLD_MESSAGE: &str =
    "q.state='queued' AND q.attempt<=1 AND q.origin IS NULL";

/// The fingerprint of an attempt that has no command: its message only waited.
pub(in crate::runtime) const NEVER_SENT: &str = "never-sent";

/// A stored message that waits since too long ago. One a person asked for
/// again has its time from then.
pub(in crate::runtime) fn waited_too_long(message: &Value, now: i64) -> bool {
    message["state"] == "queued"
        && message["origin"].is_null()
        && message["attempt"].as_i64().unwrap_or(1) <= 1
        && message["created_at"]
            .as_i64()
            .is_some_and(|at| at < now - TOO_OLD_MS)
}

impl RuntimeControl {
    /// End every one there is, a batch in a round. Returns in how many
    /// conversations.
    pub(in crate::runtime) async fn end_leftovers_once(&self, now: i64) -> Result<usize, ApiError> {
        let left: Vec<(String, String)> = sqlx::query_as(&format!("SELECT e.workspace_id,e.session_id FROM zuse_rust_task_command_execution e WHERE ((e.state='queued' AND e.created_at<$1) OR (e.state IN ('starting','running') AND e.updated_at<$1)) AND {OLD_ATTEMPT} UNION SELECT q.workspace_id,q.session_id FROM zuse_rust_task_command_queue q WHERE {OLD_MESSAGE} AND q.created_at<$1 LIMIT $2"))
            .bind(now - TOO_OLD_MS).bind(BATCH).fetch_all(&self.pool).await?;
        let mut done = 0;
        for (id, session) in left {
            match self.end_leftovers(&id, &session, now).await {
                Ok(0) => {}
                Ok(ended) => {
                    tracing::warn!(workspace = %id, ended, "Commands nobody ran for a week ended");
                    done += 1;
                }
                Err(error) => {
                    tracing::warn!(workspace = %id, code = error.code, "Old commands not ended yet")
                }
            }
        }
        let forgotten: Vec<(String, String)> = sqlx::query_as(&format!("SELECT DISTINCT q.workspace_id,q.session_id FROM zuse_rust_task_command_queue q JOIN api_cloud_workspaces w USING(workspace_id) WHERE {FORGOTTEN} AND w.desired_state<>'deleted' LIMIT $1"))
            .bind(BATCH).fetch_all(&self.pool).await?;
        for (id, session) in forgotten {
            match self.look_again(&id, &session, now).await {
                Ok(0) => {}
                Ok(found) => {
                    tracing::warn!(workspace = %id, session = %session, found, "Messages that waited with no job to send them");
                    done += 1;
                }
                Err(error) => {
                    tracing::warn!(workspace = %id, code = error.code, "Messages with no job not looked at yet")
                }
            }
        }
        Ok(done)
    }

    /// The conversation's messages that wait with no job: the ones written
    /// within [`GIVES_UP_MS`] and those a person holds back get one, the
    /// others end, and their Intern hears of it. Returns how many there were.
    async fn look_again(&self, id: &str, session: &str, now: i64) -> Result<usize, ApiError> {
        let mut tx = self.pool.begin().await?;
        let (row, _, _) = locked_workspace_with(&mut tx, id, WorkspaceLock::Command).await?;
        let waiting: Vec<(Value, bool)> = sqlx::query_as(&format!("SELECT to_jsonb(q),{PERSON_HOLDS} FROM zuse_rust_task_command_queue q WHERE q.workspace_id=$1 AND q.session_id=$2 AND {FORGOTTEN} ORDER BY q.position,q.queue_id FOR UPDATE OF q"))
            .bind(id).bind(session).fetch_all(&mut *tx).await?;
        if waiting.is_empty() {
            return Ok(0);
        }
        for (message, person_holds) in &waiting {
            if !person_holds && message["updated_at"].as_i64().unwrap_or(0) <= now - GIVES_UP_MS {
                self.gives_up_tx(&mut tx, &row, session, message, now)
                    .await?;
            }
        }
        self.enqueue_task_drain_tx(&mut tx, &row, session, now)
            .await?;
        tx.commit().await?;
        self.notify_task_drain();
        Ok(waiting.len())
    }

    /// A waiting message is not sent any more: it reads as not started, with
    /// Retry.
    pub(in crate::runtime) async fn gives_up_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        session: &str,
        message: &Value,
        now: i64,
    ) -> Result<(), ApiError> {
        let id = required(row, "workspace_id")?;
        let command = self.never_sent_tx(tx, row, session, message, now).await?;
        transitions::unsendable_tx(tx, id, &command, "not_started", now).await?;
        self.ended_tx(tx, row, &[command], now).await
    }

    /// What nobody ran for a week, in one conversation. No Intern is told: that would be a new
    /// message about something from long ago, and could start its computer.
    pub(in crate::runtime) async fn end_leftovers(
        &self,
        id: &str,
        session: &str,
        now: i64,
    ) -> Result<usize, ApiError> {
        let mut tx = self.pool.begin().await?;
        let (row, _, _) = locked_workspace_with(&mut tx, id, WorkspaceLock::Command).await?;
        let before = now - TOO_OLD_MS;
        let waiting: Vec<Value> = sqlx::query_scalar(&format!("SELECT to_jsonb(q) FROM zuse_rust_task_command_queue q WHERE q.workspace_id=$1 AND q.session_id=$2 AND {OLD_MESSAGE} AND q.created_at<$3 ORDER BY q.position,q.queue_id FOR UPDATE"))
            .bind(id).bind(session).bind(before).fetch_all(&mut *tx).await?;
        for message in &waiting {
            self.never_sent_tx(&mut tx, &row, session, message, now)
                .await?;
        }
        let ended = transitions::too_old_tx(&mut tx, id, session, before, now).await?;
        if ended.is_empty() {
            return Ok(0);
        }
        let mut release = vec![];
        for command in &ended {
            release.extend(
                self.settle_command_assets_tx(&mut tx, id, command, now)
                    .await?,
            );
        }
        super::super::mailbox::lane_freed_tx(&mut tx, id, session).await?;
        self.enqueue_task_drain_tx(&mut tx, &row, session, now)
            .await?;
        tx.commit().await?;
        if !release.is_empty()
            && let Err(error) = self.release_assets(id, &release, now).await
        {
            tracing::warn!(code = error.code, "Attachment object release deferred");
        }
        Ok(ended.len())
    }

    /// Give a message that only waited the attempt it ends with, and name it.
    /// It has no command: nothing was made for a computer.
    pub(super) async fn never_sent_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        session: &str,
        message: &Value,
        now: i64,
    ) -> Result<String, ApiError> {
        let id = required(row, "workspace_id")?;
        let owner = required(row, "account_id")?;
        let message_id = required(message, "message_id")?;
        let attempt = message["attempt"].as_i64().unwrap_or(1);
        let command = super::super::messages::attempt_id(message_id, attempt);
        let input = self
            .open_queue_input(row, session, message)
            .unwrap_or_else(|_| wire::Input::text(String::new()));
        let shown =
            json!({"messageId":message_id,"text":input.text,"attachments":input.attachments});
        let presentation = self
            .master
            .seal_api(
                &context(owner, id, session, "presentation", &command),
                &shown.to_string(),
            )
            .map_err(ApiError::unavailable_because(
                "cloud_task_command_encryption_failed",
            ))?;
        let queue_id = required(message, "queue_id")?;
        if !transitions::sent_tx(&mut **tx, id, session, queue_id, &command, now).await? {
            return Err(error("cloud_task_queue_changed"));
        }
        transitions::attempt_tx(
            &mut **tx,
            transitions::Sealed {
                workspace: id,
                command: &command,
                session,
                message: Some(message_id),
                fingerprint: NEVER_SENT,
                presentation,
                now: message["created_at"].as_i64().unwrap_or(now),
            },
        )
        .await?;
        let holder = crate::runtime::assets::Holder::Command {
            session,
            command: &command,
        };
        self.hold_assets_tx(tx, id, holder, &input.attachments, now)
            .await?;
        Ok(command)
    }
}
