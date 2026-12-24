//! Send a conversation's next waiting message, only after its author is
//! authorized again, and only its last edited text.
use super::*;
use crate::access::Access;
use crate::runtime::task_commands::leftovers;
use wire::{QUEUE_COMPUTER_ASLEEP, QUEUE_PAUSED, QUEUE_REVIEW_REQUIRED};

/// Holds this pass decides, as written to the drain's `last_error`; cleared
/// once none applies. Servers before the review gate ended wrote the last.
const QUEUE_HELD: [&str; 4] = [
    QUEUE_PAUSED,
    QUEUE_COMPUTER_ASLEEP,
    held::OPENING,
    QUEUE_REVIEW_REQUIRED,
];

/// A turn that has not ended. A message sent into it counts from the moment
/// it is sealed: its turn may be over when the computer gets it, and then it
/// is the next one by itself.
const TURN_RUNNING: &str = "SELECT EXISTS(SELECT 1 FROM zuse_rust_task_command_execution e JOIN zuse_rust_mailbox_commands c USING(workspace_id,command_id) WHERE e.workspace_id=$1 AND e.session_id=$2 AND e.state IN ('queued','starting','running','waiting-input') AND (c.lane LIKE 'task-execution:%' OR (c.lane='task-control:'||e.session_id AND c.envelope->>'kind'='zuse.session.steer' AND e.message_id IS NOT NULL)))";

/// Whether `q` was typed in one of our apps, by the sender recorded with it.
/// Only such a message can join a turn, so only another one holds it up;
/// what a chat app, a pull request or a thread sent waits for the turn's end
/// in its own order. Rows from before the sender was recorded are apps'.
pub(super) const TYPED: &str = "COALESCE(q.origin,'app') IN ('app','launch')";

/// The waiting message that is looked at next: the first one, and while a
/// turn runs the first typed one. Nothing behind it passes it.
pub(in crate::runtime) static FRONT: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    format!(
        "SELECT q.queue_id FROM zuse_rust_task_command_queue q WHERE q.workspace_id=$1 AND q.session_id=$2 AND q.state='queued' ORDER BY (NOT {TYPED} AND ({TURN_RUNNING})),q.position,q.queue_id LIMIT 1"
    )
});

/// The command a waiting message's attempt is sealed as. A pass repeated over
/// the same attempt names the same command, a retry the next one. An id too
/// long to carry the attempt is shortened to its digest.
pub(in crate::runtime) fn attempt_id(message: &str, attempt: i64) -> String {
    let id = format!("{message}:{attempt}");
    if id.len() <= 512 {
        id
    } else {
        format!("message-{}:{attempt}", hash(message))
    }
}

/// The drain job this pass runs for.
struct Job<'a> {
    workspace: &'a str,
    session: &'a str,
    revision: i64,
}
impl Job<'_> {
    /// Try again later, saying why the queue holds next to it in every app.
    async fn again_tx(
        &self,
        conn: &mut sqlx::PgConnection,
        held: Option<&str>,
        now: i64,
    ) -> Result<(), ApiError> {
        sqlx::query("UPDATE zuse_rust_task_command_drains SET next_attempt_at=$4,last_error=CASE WHEN $5::text IS NOT NULL THEN $5 WHEN last_error=ANY($6) THEN NULL ELSE last_error END WHERE workspace_id=$1 AND session_id=$2 AND revision=$3")
            .bind(self.workspace).bind(self.session).bind(self.revision).bind(now + 30_000).bind(held).bind(&QUEUE_HELD[..]).execute(conn).await?;
        Ok(())
    }
}

impl RuntimeControl {
    pub(in crate::runtime) async fn promote_next(
        &self,
        job: &Value,
        now: i64,
    ) -> Result<(), ApiError> {
        let job = Job {
            workspace: required(job, "workspace_id")?,
            session: required(job, "session_id")?,
            revision: job["revision"].as_i64().unwrap_or(0),
        };
        let (id, session) = (job.workspace, job.session);
        let preview: Option<Value> = sqlx::query_scalar(&format!("SELECT to_jsonb(q) FROM zuse_rust_task_command_queue q WHERE workspace_id=$1 AND session_id=$2 AND state='queued' AND queue_id=({})", *FRONT))
            .bind(id).bind(session).fetch_optional(&self.pool).await?;
        let Some(preview) = preview else {
            return self.look_at_sealed(&job, now).await;
        };
        if leftovers::waited_too_long(&preview, now) {
            self.end_leftovers(id, session, now).await?;
            return Ok(());
        }
        // Who wrote it may do is looked up before anything is locked.
        let actor = required(&preview, "actor_id")?;
        let fresh = self.scope_access(id, Some(actor), true).await?;
        let mut tx = self.pool.begin().await?;
        let (workspace, _, _) = locked_workspace_with(&mut tx, id, WorkspaceLock::Command).await?;
        let personal = Access {
            actor: crate::auth::Principal {
                account_id: actor.into(),
            },
            owner_id: required(&workspace, "account_id")?.into(),
            scope: crate::access::Scope::Personal,
            membership: None,
        };
        if fresh.is_none()
            && (personal.owner_id != actor || personal.owner_id.starts_with("organization:"))
        {
            return Err(error("cloud_task_queue_author_changed"));
        }
        let sharing_changed = fresh
            .as_ref()
            .is_some_and(|(_, policy)| !policy.matches(&workspace));
        let author = fresh.as_ref().map_or(&personal, |(access, _)| access);
        if self
            .promote_tx(
                &mut tx,
                &workspace,
                &job,
                &preview,
                author,
                sharing_changed,
                now,
            )
            .await?
        {
            tx.commit().await?;
            self.notify_task_drain();
        } else {
            tx.commit().await?;
        }
        Ok(())
    }

    /// Nothing waited in the conversation's queue. A message sealed for a
    /// computer that has not begun it is the wake rule's until the computer
    /// has it: the rule is asked here, on the drain's timer. The job ends
    /// once there is nothing more to ask for.
    ///
    /// That is decided under the computer's lock, which every message is
    /// accepted under. A job's `revision` alone does not say that nothing new
    /// came: it starts at 1 again when another pass ended the job before, and
    /// the message accepted since would wait with no job for good.
    async fn look_at_sealed(&self, job: &Job<'_>, now: i64) -> Result<(), ApiError> {
        let (id, session) = (job.workspace, job.session);
        let mut tx = self.pool.begin().await?;
        let (workspace, _, _) = locked_workspace_with(&mut tx, id, WorkspaceLock::Command).await?;
        let (waits, sealed): (bool, bool) = sqlx::query_as(&format!("SELECT EXISTS(SELECT 1 FROM zuse_rust_task_command_queue q WHERE q.workspace_id=$1 AND q.session_id=$2 AND q.state='queued'),EXISTS(SELECT 1 FROM zuse_rust_task_command_queue q WHERE q.workspace_id=$1 AND q.session_id=$2 AND {})", wake::SEALED))
            .bind(id).bind(session).fetch_one(&mut *tx).await?;
        if waits {
            // Accepted since this pass looked: its job is still due.
            return Ok(());
        }
        let wake = if sealed {
            self.evaluate_tx(&mut tx, &workspace, now).await?
        } else {
            wake::Wake::NotWanted
        };
        if sealed && wake.again(&workspace) {
            job.again_tx(&mut *tx, None, now).await?;
        } else {
            sqlx::query("DELETE FROM zuse_rust_task_command_drains WHERE workspace_id=$1 AND session_id=$2 AND revision=$3")
                .bind(id).bind(session).bind(job.revision).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        if wake.started() {
            self.notify_task_drain();
        }
        Ok(())
    }

    /// The one place a waiting message becomes a sent one by itself. True
    /// when it did, or its computer now wakes for it: look again at once. An error keeps it waiting with that code as its reason.
    #[allow(clippy::too_many_arguments)]
    async fn promote_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        workspace: &Value,
        job: &Job<'_>,
        preview: &Value,
        author: &Access,
        sharing_changed: bool,
        now: i64,
    ) -> Result<bool, ApiError> {
        let (id, session) = (job.workspace, job.session);
        self.authorize_task_command_row(workspace, author, true)?;
        crate::billing::workspace_plan::require_plan(&mut **tx, &author.owner_id, now).await?;
        crate::billing::require_member_capacity(
            tx,
            &author.owner_id,
            crate::billing::turn_member(
                workspace,
                author.membership.as_ref().map(|member| member.id.as_str()),
            ),
            now,
        )
        .await?;
        if let Some(code) = held::computer(workspace) {
            return Err(error(code));
        }
        // Its computer still has to wake before it can register it.
        let opening = self
            .session_awaits_computer_tx(tx, workspace, session)
            .await?;
        if sharing_changed {
            return Err(error("workspace_sharing_changed"));
        }
        let first: Option<Value> = sqlx::query_scalar(&format!("SELECT to_jsonb(q) FROM zuse_rust_task_command_queue q WHERE workspace_id=$1 AND session_id=$2 AND state='queued' AND queue_id=({}) FOR UPDATE", *FRONT))
            .bind(id).bind(session).fetch_optional(&mut **tx).await?;
        let Some(message) = first else {
            return Ok(false);
        };
        if message["queue_id"] != preview["queue_id"]
            || message["revision"] != preview["revision"]
            || message["actor_id"] != preview["actor_id"]
        {
            // Another pass sent the one looked up, or what is first changed
            // since: look up that one's author.
            return Ok(true);
        }
        if message["actor"]
            != serde_json::to_value(authorized_actor(author))
                .map_err(|_| error("cloud_task_queue_author_changed"))?
        {
            return Err(error("cloud_task_queue_author_changed"));
        }
        // A stale edit lease still holds it. A paused or sleeping computer
        // keeps its queue without starting anything.
        let paused: bool = sqlx::query_scalar("SELECT queue_paused FROM zuse_rust_task_command_sessions WHERE workspace_id=$1 AND session_id=$2 AND state='active'")
            .bind(id).bind(session).fetch_one(&mut **tx).await?;
        let busy: bool = sqlx::query_scalar(TURN_RUNNING)
            .bind(id)
            .bind(session)
            .fetch_one(&mut **tx)
            .await?;
        let moving = crate::runtime::handoff::fence_tx(tx, id, session, now).await?;
        let asleep = workspace["desired_state"] != "ready";
        let held = paused
            || opening
            || moving.is_some()
            || asleep
            || !message["edit_lease_hash"].is_null();
        if busy
            && !held
            && message["joins_turn"] == true
            && self
                .join_waiting_tx(tx, workspace, job, &message, author, now)
                .await?
        {
            // The next one is looked at now.
            sqlx::query("UPDATE zuse_rust_task_command_drains SET next_attempt_at=$4,last_error=NULL WHERE workspace_id=$1 AND session_id=$2 AND revision=$3")
                .bind(id).bind(session).bind(job.revision).bind(now).execute(&mut **tx).await?;
            return Ok(true);
        }
        if held || busy {
            let code = if moving.is_some() {
                moving
            } else if paused {
                Some(QUEUE_PAUSED)
            } else if asleep {
                Some(QUEUE_COMPUTER_ASLEEP)
            } else if opening {
                Some(held::OPENING)
            } else {
                None
            };
            // The computer sleeps: the wake rule looks again at what waits,
            // and says why when it stays asleep.
            let mut code = code;
            let mut woke = false;
            if code == Some(QUEUE_COMPUTER_ASLEEP) {
                let wake = self.evaluate_tx(tx, workspace, now).await?;
                woke = wake.started();
                code = wake.held().or(code);
            }
            job.again_tx(&mut **tx, code.map(held::queue_error), now)
                .await?;
            if woke {
                // It wakes: look again at once.
                sqlx::query("UPDATE zuse_rust_task_command_drains SET next_attempt_at=$4 WHERE workspace_id=$1 AND session_id=$2 AND revision=$3")
                    .bind(id).bind(session).bind(job.revision).bind(now).execute(&mut **tx).await?;
            }
            transitions::hold_first_tx(&mut **tx, id, session, code, now).await?;
            return Ok(woke);
        }
        let input = self.open_queue_input(workspace, session, &message)?;
        let owner = required(workspace, "account_id")?;
        let gone = match self
            .verify_launch_assets(tx, owner, id, &input.attachments)
            .await
        {
            Ok(()) => false,
            // Waiting longer than its files are kept: it can never be sent,
            // so it ends here instead of holding up the ones behind it.
            Err(refused) if refused.code == retry::FILES_GONE => true,
            Err(refused) => return Err(refused),
        };
        let message_id = required(&message, "message_id")?;
        let queue_id = required(&message, "queue_id")?;
        let command = attempt_id(message_id, message["attempt"].as_i64().unwrap_or(1));
        let sent_as = self.sent_as(workspace, &message)?;
        let payload = self
            .queued_run_tx(tx, workspace, session, &sent_as.message_id, &input)
            .await?;
        self.task_seal_queued_tx(
            tx,
            workspace,
            author,
            &command,
            session,
            &sent_as.message_id,
            &payload,
            &input.attachments,
            None,
            input.source.as_ref(),
            sent_as.cut_off,
            now,
        )
        .await?;
        if !transitions::sent_tx(&mut **tx, id, session, queue_id, &command, now).await? {
            return Err(error("cloud_task_queue_changed"));
        }
        if gone {
            transitions::unsendable_tx(tx, id, &command, retry::FILES_GONE, now).await?;
            tracing::warn!(workspace = %id, "Message failed: its files expired while it waited");
            self.ended_tx(tx, workspace, &[command], now).await?;
            self.enqueue_task_drain_tx(tx, workspace, session, now)
                .await?;
            return Ok(true);
        }
        // Sent: whatever it was waiting for is over.
        sqlx::query("UPDATE zuse_rust_task_command_drains SET next_attempt_at=$4,last_error=NULL WHERE workspace_id=$1 AND session_id=$2 AND revision=$3")
            .bind(id).bind(session).bind(job.revision).bind(now + 30_000).execute(&mut **tx).await?;
        Ok(true)
    }

    /// A waiting message that was sent to join the turn joins it. False,
    /// with nothing left behind, when the turn has not told its id yet
    /// (`task_commands/progress.rs` asks again as soon as it has) or can't
    /// take the message: it brings files, or the turn just ended.
    #[allow(clippy::too_many_arguments)]
    async fn join_waiting_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        workspace: &Value,
        job: &Job<'_>,
        message: &Value,
        author: &Access,
        now: i64,
    ) -> Result<bool, ApiError> {
        let input = self.open_queue_input(workspace, job.session, message)?;
        if !input.attachments.is_empty() || !input.computer_files.is_empty() {
            return Ok(false);
        }
        let join = wire::Request {
            command_id: attempt_id(
                required(message, "message_id")?,
                message["attempt"].as_i64().unwrap_or(1),
            ),
            session_id: job.session.to_owned(),
            wake: Default::default(),
            action: wire::Action::SteerNow {
                explicit: false,
                queue_id: required(message, "queue_id")?.to_owned(),
                revision: message["revision"].as_i64().unwrap_or(1),
                based_on: None,
            },
        };
        let mut attempt = sqlx::Acquire::begin(&mut **tx).await?;
        match self
            .task_queue_action_tx(&mut attempt, workspace, author, &join, Origin::App, now)
            .await
        {
            Ok(_) => {
                attempt.commit().await?;
                Ok(true)
            }
            Err(refused) if refused.code.starts_with("cloud_task_steer_") => {
                attempt.rollback().await?;
                Ok(false)
            }
            Err(refused) => Err(refused),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_attempt_is_named_by_its_message_and_always_fits() {
        assert_eq!(attempt_id("message", 1), "message:1");
        assert_ne!(attempt_id("message", 1), attempt_id("message", 2));
        let (a, b) = ("a".repeat(512), format!("{}b", "a".repeat(511)));
        assert!(attempt_id(&a, 1).len() <= 512);
        assert_ne!(attempt_id(&a, 1), attempt_id(&b, 1));
    }
}
