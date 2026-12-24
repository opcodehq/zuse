//! An Intern's worker threads run on their own cloud computers. When one
//! finishes a turn, the server posts a short report into the Intern's
//! coordinator chat, attributed to the worker. Posting it is an ordinary
//! message from another conversation (`Origin::Report`, `messages/wake.rs`).
//! The Intern then reads the worker's reply from the worker's conversation,
//! so the report of a completed turn is posted once that reply is there. When
//! the worker's computer is lost first, the one report says that the turn
//! failed (`runtime_lost`).
//!
//! [`ThreadLink`] is the server's one view of a thread: every route that
//! wakes, messages, archives or reports a thread resolves it here.
use super::*;
use zuse_protocol::cloud_orchestration::InternThread;
use zuse_protocol::cloud_task_commands as wire;
use zuse_protocol::failure_class::FailureClass;
use zuse_protocol::presentation::intern_message::{InternSender, from_sender};

/// Progress reporting must keep working on a server whose database predates
/// Intern threads.
const THREADS_SCHEMA: &str = "SELECT to_regclass('zuse_rust_zapper_thread_reports') IS NOT NULL";
/// Retries of a report that could not be posted yet, before it is dropped.
const MAX_ATTEMPTS: i32 = 20;
/// Whether execution row `e` ran a turn of its own. Only commands on the
/// conversation's execution lane do (a run, a queued message once sent, the
/// launch prompt). Answers to a question, steers and stops ride the control
/// lane: they complete when delivered while the turn goes on, so they never
/// report a finished turn.
const TURN_COMMAND: &str = "EXISTS(SELECT 1 FROM zuse_rust_mailbox_commands c WHERE c.workspace_id=e.workspace_id AND c.command_id=e.command_id AND c.lane='task-execution:'||e.session_id)";

/// An Intern's worker thread: its own computer (`child`) and the coordinator
/// conversation on the Intern's computer (`parent`) that hears back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ThreadLink {
    pub child: String,
    pub parent: String,
    pub coordinator_chat: String,
    pub intern_id: String,
    pub worker_chat: String,
    pub name: String,
    pub initial_delivery: String,
}

impl RuntimeControl {
    pub(crate) async fn validate_intern_thread(
        &self,
        parent: &str,
        link: &InternThread,
    ) -> Result<(), ApiError> {
        let valid = |s: &str| !s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control);
        if !valid(&link.intern_id)
            || !valid(&link.coordinator_chat_id)
            || !valid(&link.worker_chat_id)
            || !valid(&link.name)
            || link.name.len() > 256
        {
            return Err(ApiError::bad_request("zapper_thread_invalid"));
        }
        let registered: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_task_command_sessions WHERE workspace_id=$1 AND session_id=$2 AND state='active')")
            .bind(parent)
            .bind(&link.coordinator_chat_id)
            .fetch_one(&self.pool)
            .await?;
        if !registered {
            return Err(ApiError::bad_request("zapper_thread_coordinator_unknown"));
        }
        Ok(())
    }

    /// Remember that `child` works for an Intern on `parent`. The coordinator
    /// chat must be a conversation registered on that computer.
    pub(crate) async fn link_intern_thread(
        &self,
        parent: &str,
        child: &str,
        link: &InternThread,
        initial_delivery: &str,
        now: i64,
    ) -> Result<(), ApiError> {
        self.validate_intern_thread(parent, link).await?;
        let mut tx = self.pool.begin().await?;
        // Progress takes the same computer lock. Whichever wins, either the
        // live progress path or the backfill below records every ended turn.
        locked_workspace(&mut tx, child).await?;
        sqlx::query("INSERT INTO zuse_rust_zapper_threads(child_workspace,parent_workspace,coordinator_chat,zapper_id,worker_chat,name,initial_delivery,created_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT(child_workspace) DO NOTHING")
            .bind(child)
            .bind(parent)
            .bind(&link.coordinator_chat_id)
            .bind(&link.intern_id)
            .bind(&link.worker_chat_id)
            .bind(&link.name)
            .bind(initial_delivery)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        if crate::db::schema::present_in(
            &mut *tx,
            "SELECT to_regclass('zuse_rust_task_command_execution') IS NOT NULL",
        )
        .await?
        {
            sqlx::query(&format!("INSERT INTO zuse_rust_zapper_thread_reports(child_workspace,command_id,state,error_code,created_at,due_at) SELECT e.workspace_id,e.command_id||':'||e.state,e.state,e.error_code,e.updated_at,$2 FROM zuse_rust_task_command_execution e WHERE e.workspace_id=$1 AND e.state IN ('completed','cancelled','failed','outcome-unknown','waiting-input') AND (e.message_id IS NOT NULL OR e.state NOT IN ('failed','outcome-unknown')) AND {TURN_COMMAND} ON CONFLICT DO NOTHING"))
                .bind(child).bind(now).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// The thread `child` runs for an Intern, if it runs one.
    pub(crate) async fn intern_thread_link(
        &self,
        child: &str,
    ) -> Result<Option<ThreadLink>, ApiError> {
        if !crate::db::schema::present_in(&mut *self.pool.acquire().await?, THREADS_SCHEMA).await? {
            return Ok(None);
        }
        let row: Option<(String, String, String, String, String, String, String)> = sqlx::query_as("SELECT child_workspace,parent_workspace,coordinator_chat,zapper_id,worker_chat,name,initial_delivery FROM zuse_rust_zapper_threads WHERE child_workspace=$1")
            .bind(child)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.map(
            |(child, parent, coordinator_chat, intern_id, worker_chat, name, initial_delivery)| {
                ThreadLink {
                    child,
                    parent,
                    coordinator_chat,
                    intern_id,
                    worker_chat,
                    name,
                    initial_delivery,
                }
            },
        ))
    }

    /// The thread `child` runs for an Intern on computer `parent`: only that
    /// Intern's computer may wake, message without choosing an agent, or
    /// archive it.
    pub(crate) async fn intern_thread_of(
        &self,
        parent: &str,
        child: &str,
    ) -> Result<Option<ThreadLink>, ApiError> {
        Ok(self
            .intern_thread_link(child)
            .await?
            .filter(|link| link.parent == parent))
    }

    /// A turn of `child` ended, or waits for input: queue a report when it
    /// works for an Intern. Only a command that ran a turn reports: answering
    /// the thread's question is not the end of its turn. Runs in the progress
    /// transaction.
    pub(in crate::runtime) async fn queue_intern_report_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        child: &str,
        command: &str,
        state: wire::ExecutionState,
        error: Option<&str>,
        now: i64,
    ) -> Result<(), ApiError> {
        if !(state.terminal() || state == wire::ExecutionState::WaitingInput)
            || !crate::db::schema::present_in(tx, THREADS_SCHEMA).await?
        {
            return Ok(());
        }
        let state = serde_json::to_value(state)
            .ok()
            .and_then(|s| s.as_str().map(str::to_owned))
            .unwrap_or_default();
        // A turn that waited for input and then ended reports both.
        sqlx::query(&format!("INSERT INTO zuse_rust_zapper_thread_reports(child_workspace,command_id,state,error_code,created_at,due_at) SELECT $1,$2,$3,$4,$5,$5 WHERE EXISTS(SELECT 1 FROM zuse_rust_zapper_threads WHERE child_workspace=$1) AND EXISTS(SELECT 1 FROM zuse_rust_task_command_execution e WHERE e.workspace_id=$1 AND e.command_id=$6 AND {TURN_COMMAND}) ON CONFLICT DO NOTHING"))
            .bind(child)
            .bind(format!("{command}:{state}"))
            .bind(state)
            .bind(error)
            .bind(now)
            .bind(command)
            .execute(&mut **tx)
            .await?;
        Ok(())
    }

    /// Whether the reply of turn `turn` is among the newest `limit` messages
    /// stored for the conversation `session` of `child`, and finished.
    async fn thread_reply_stored(
        &self,
        child: &str,
        session: &str,
        turn: &str,
        limit: i64,
    ) -> Result<bool, ApiError> {
        let newest: Vec<(String, i64, String)> = sqlx::query_as("SELECT w.account_id,m.message_sequence,m.ciphertext FROM zuse_rust_task_history_messages m JOIN api_cloud_workspaces w USING(workspace_id) WHERE m.workspace_id=$1 AND m.session_id=$2 ORDER BY m.message_sequence DESC LIMIT $3")
            .bind(child)
            .bind(session)
            .bind(limit)
            .fetch_all(&self.pool)
            .await?;
        for (owner, sequence, ciphertext) in newest {
            // An entry that can't be read is not a reply the Intern can read.
            let Some(entry) = self
                .master
                .open_api(
                    &super::task_history::history_context(&owner, child, session, Some(sequence)),
                    &ciphertext,
                )
                .ok()
                .and_then(|plain| serde_json::from_slice::<Value>(&plain).ok())
            else {
                continue;
            };
            if entry["id"] == turn && entry["role"] == "assistant" {
                return Ok(entry["status"] != "streaming");
            }
        }
        Ok(false)
    }

    /// Post one due report into its coordinator chat. Returns whether one was
    /// handled, so a sweep can run until none is due.
    pub async fn deliver_intern_reports_once(&self, now: i64) -> Result<bool, ApiError> {
        if !crate::db::schema::present_in(&mut *self.pool.acquire().await?, THREADS_SCHEMA).await? {
            return Ok(false);
        }
        let due: Option<(String, String, String, Option<String>, i32, i64)> = sqlx::query_as("SELECT child_workspace,command_id,state,error_code,attempts,created_at FROM zuse_rust_zapper_thread_reports WHERE due_at<=$1 ORDER BY due_at LIMIT 1")
            .bind(now)
            .fetch_optional(&self.pool)
            .await?;
        let Some((child, command, state, error, attempts, created)) = due else {
            return Ok(false);
        };
        let done = || async {
            sqlx::query("DELETE FROM zuse_rust_zapper_thread_reports WHERE child_workspace=$1 AND command_id=$2")
                .bind(&child)
                .bind(&command)
                .execute(&self.pool)
                .await
        };
        let Some(ThreadLink {
            parent,
            coordinator_chat: coordinator,
            intern_id: intern,
            worker_chat: worker,
            name,
            initial_delivery,
            ..
        }) = self.intern_thread_link(&child).await?
        else {
            done().await?;
            return Ok(true);
        };
        let row: Option<Value> = sqlx::query_scalar(
            "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id=$1",
        )
        .bind(&parent)
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = row else {
            done().await?;
            return Ok(true);
        };
        let turn = command
            .rsplit_once(':')
            .map_or(command.as_str(), |(turn, _)| turn);
        // The execution turn id is the assistant message id, not the command
        // id. Keep it in the report so delayed delivery cannot read a later turn.
        let reply: Option<(String, String, Option<String>)> = sqlx::query_as("SELECT turn_id,session_id,storage_incarnation_id FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND command_id=$2 AND turn_id IS NOT NULL")
            .bind(&child).bind(turn).fetch_optional(&self.pool).await?;
        // The worker says that its turn ended before it stores what the turn
        // wrote. Posted in between, the report starts a coordinator turn that
        // finds no reply. So it waits, however slow the worker is, until the
        // reply is there or the worker's computer can't store it any more.
        let mut lost = false;
        if let Some((reply, session, disk)) = &reply
            && state == "completed"
        {
            let worker: Value = sqlx::query_scalar(
                "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id=$1",
            )
            .bind(&child)
            .fetch_optional(&self.pool)
            .await?
            .unwrap_or_default();
            // Asked before the reply is looked for: one stored just before
            // the computer stopped is found.
            lost = self.heard_the_last_of(&worker, disk.as_deref(), created, now);
            // A new reply is among the newest messages. The last look is at
            // all of them: the conversation may have long gone past the turn.
            let newest = if lost { i64::MAX } else { 64 };
            if self
                .thread_reply_stored(&child, session, reply, newest)
                .await?
            {
                lost = false;
            } else if !lost {
                sqlx::query("UPDATE zuse_rust_zapper_thread_reports SET due_at=$3 WHERE child_workspace=$1 AND command_id=$2")
                    .bind(&child)
                    .bind(&command)
                    .bind(now + ((now - created) / 10).clamp(1_000, 10_000))
                    .execute(&self.pool)
                    .await?;
                return Ok(true);
            }
        }
        // An Intern told "completed" would look for a reply that never comes,
        // and start the work again.
        let (state, error, reply) = if lost {
            (
                "failed".to_owned(),
                Some(FailureClass::RuntimeLost.as_str().to_owned()),
                None,
            )
        } else {
            (state, error, reply)
        };
        let reply = reply.map(|(reply, ..)| reply);
        let delivery: Option<String> = sqlx::query_scalar("SELECT a.command_id FROM zuse_rust_task_command_actions a JOIN zuse_rust_task_command_queue q ON q.workspace_id=a.workspace_id AND q.session_id=a.session_id AND q.queue_id=a.acceptance->>'id' WHERE q.workspace_id=$1 AND q.claimed_command_id=$2 ORDER BY a.created_at LIMIT 1")
            .bind(&child).bind(turn).fetch_optional(&self.pool).await?;
        let delivery = delivery
            .as_deref()
            .or_else(|| (turn == launch_command_id(&child)).then_some(initial_delivery.as_str()))
            .unwrap_or_default();
        let body = format!(
            "Status: {state}{}\nTurn: {turn}\nDelivery: {delivery}\nReply: {}\n{}",
            error.map(|e| format!(" ({e})")).unwrap_or_default(),
            reply.as_deref().unwrap_or_default(),
            if state == "waiting-input" {
                "The thread is waiting for an answer on its own computer."
            } else if lost {
                "The thread's computer was lost before it stored the turn's reply. There is no result."
            } else {
                "The thread finished a turn on its own computer."
            }
        );
        let text = from_sender(
            &InternSender {
                intern_id: intern,
                chat_id: worker,
                name,
                avatar: None,
                person: None,
                activity: true,
            },
            &body,
        );
        let id = format!("zapper-report-{}", hash(&format!("{child}\n{command}")));
        let message = super::messages::NewMessage {
            session: coordinator,
            command: id.clone(),
            id: format!("{id}-message"),
            input: wire::Input::text(text),
            origin: super::messages::Origin::Report,
        };
        let result = match Self::computer_access(&row) {
            Ok(access) => match self.accept_message(&parent, &access, message, now).await {
                Ok(_) => {
                    queue_worker_replies(
                        &self.pool,
                        &self.master,
                        &child,
                        &command,
                        &format!("{id}-message"),
                        now,
                    )
                    .await
                }
                Err(error) => Err(error),
            },
            Err(error) => Err(error),
        };
        match result {
            Ok(()) => {
                done().await?;
            }
            // The coordinator chat or its access is gone: it can never land.
            Err(error)
                if matches!(error.status.as_u16(), 400 | 403 | 404)
                    || attempts + 1 >= MAX_ATTEMPTS =>
            {
                tracing::warn!(code = error.code, "Intern thread report dropped");
                done().await?;
            }
            Err(error) => {
                tracing::debug!(code = error.code, "Intern thread report deferred");
                let backoff = 1000i64 << attempts.clamp(0, 16);
                sqlx::query("UPDATE zuse_rust_zapper_thread_reports SET attempts=attempts+1,due_at=$3 WHERE child_workspace=$1 AND command_id=$2")
                    .bind(&child)
                    .bind(&command)
                    .bind(now + backoff.min(10 * 60 * 1000))
                    .execute(&self.pool)
                    .await?;
            }
        }
        Ok(true)
    }
}

/// The coordinator turn that spawned a worker thread, resolved once from
/// runtime-owned tables before fanning out to external chat adapters.
pub(crate) struct WorkerReportOrigin {
    pub child_workspace: String,
    pub parent_workspace: String,
    pub coordinator_chat: String,
    pub intern_id: String,
    pub origin_message: String,
    pub thread_created_at: i64,
    pub report_id: String,
    pub reply_message: String,
    pub now: i64,
}

/// Resolve the originating coordinator message for `child` from runtime tables,
/// then notify every external chat adapter (Slack, Discord) across the sink seam.
pub(crate) async fn queue_worker_replies(
    pool: &sqlx::PgPool,
    master: &crate::crypto::MasterKey,
    child: &str,
    report: &str,
    reply_message: &str,
    now: i64,
) -> Result<(), ApiError> {
    use sqlx::Row;
    let Some(row) = sqlx::query(
        "SELECT t.parent_workspace,t.coordinator_chat,t.zapper_id,t.created_at,e.message_id AS origin_message \
         FROM zuse_rust_zapper_threads t \
         JOIN LATERAL ( \
             SELECT message_id FROM zuse_rust_task_command_execution \
             WHERE workspace_id=t.parent_workspace AND session_id=t.coordinator_chat \
               AND message_id IS NOT NULL AND created_at<=t.created_at \
             ORDER BY created_at DESC LIMIT 1 \
         ) e ON true \
         WHERE t.child_workspace=$1",
    )
    .bind(child)
    .fetch_optional(pool)
    .await?
    else {
        return Ok(());
    };
    let origin = WorkerReportOrigin {
        child_workspace: child.to_owned(),
        parent_workspace: row.get("parent_workspace"),
        coordinator_chat: row.get("coordinator_chat"),
        intern_id: row.get("zapper_id"),
        origin_message: row.get("origin_message"),
        thread_created_at: row.get("created_at"),
        report_id: report.to_owned(),
        reply_message: reply_message.to_owned(),
        now,
    };
    crate::slack::queue_worker_reply(pool, master, &origin).await?;
    crate::discord::queue_worker_reply(pool, master, &origin).await?;
    Ok(())
}
