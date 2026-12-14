//! A Zapper's worker threads run on their own cloud computers. When one
//! finishes a turn, the server posts a short report into the Zapper's
//! coordinator chat, attributed to the worker. Posting it is an ordinary
//! command admission, so it wakes the coordinator's computer if it sleeps.
//! The Zapper then reads the worker's reply from the worker's conversation.
use super::*;
use zuse_protocol::cloud_orchestration::ZapperThread;
use zuse_protocol::cloud_task_commands as wire;
use zuse_protocol::presentation::zapper_message::{ZapperSender, from_sender};

/// Progress reporting must keep working on a server whose database predates
/// Zapper threads.
const THREADS_SCHEMA: &str = "SELECT to_regclass('zuse_rust_zapper_thread_reports') IS NOT NULL";
/// Retries of a report that could not be posted yet, before it is dropped.
const MAX_ATTEMPTS: i32 = 20;

impl RuntimeControl {
    pub(crate) async fn validate_zapper_thread(
        &self,
        parent: &str,
        link: &ZapperThread,
    ) -> Result<(), ApiError> {
        let valid = |s: &str| !s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control);
        if !valid(&link.zapper_id)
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

    /// Remember that `child` works for a Zapper on `parent`. The coordinator
    /// chat must be a conversation registered on that computer.
    pub(crate) async fn link_zapper_thread(
        &self,
        parent: &str,
        child: &str,
        link: &ZapperThread,
        initial_delivery: &str,
        now: i64,
    ) -> Result<(), ApiError> {
        self.validate_zapper_thread(parent, link).await?;
        let mut tx = self.pool.begin().await?;
        // Progress takes the same computer lock. Whichever wins, either the
        // live progress path or the backfill below records every ended turn.
        locked_workspace(&mut tx, child).await?;
        sqlx::query("INSERT INTO zuse_rust_zapper_threads(child_workspace,parent_workspace,coordinator_chat,zapper_id,worker_chat,name,initial_delivery,created_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT(child_workspace) DO NOTHING")
            .bind(child)
            .bind(parent)
            .bind(&link.coordinator_chat_id)
            .bind(&link.zapper_id)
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
            sqlx::query("INSERT INTO zuse_rust_zapper_thread_reports(child_workspace,command_id,state,error_code,created_at,due_at) SELECT workspace_id,command_id||':'||state,state,error_code,updated_at,$2 FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND state IN ('completed','cancelled','failed','outcome-unknown','waiting-input') ON CONFLICT DO NOTHING")
                .bind(child).bind(now).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Whether `child` is a worker thread of a Zapper on `parent`.
    pub(crate) async fn is_zapper_thread(
        &self,
        parent: &str,
        child: &str,
    ) -> Result<bool, ApiError> {
        if !crate::db::schema::present_in(&mut *self.pool.acquire().await?, THREADS_SCHEMA).await? {
            return Ok(false);
        }
        Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_zapper_threads WHERE child_workspace=$1 AND parent_workspace=$2)")
            .bind(child)
            .bind(parent)
            .fetch_one(&self.pool)
            .await?)
    }

    /// A turn of `child` ended, or waits for input: queue a report when it
    /// works for a Zapper. Runs in the progress transaction.
    pub(in crate::runtime) async fn queue_zapper_report_tx(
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
        sqlx::query("INSERT INTO zuse_rust_zapper_thread_reports(child_workspace,command_id,state,error_code,created_at,due_at) SELECT $1,$2,$3,$4,$5,$5 WHERE EXISTS(SELECT 1 FROM zuse_rust_zapper_threads WHERE child_workspace=$1) ON CONFLICT DO NOTHING")
            .bind(child)
            .bind(format!("{command}:{state}"))
            .bind(state)
            .bind(error)
            .bind(now)
            .execute(&mut **tx)
            .await?;
        Ok(())
    }

    /// Post one due report into its coordinator chat. Returns whether one was
    /// handled, so a sweep can run until none is due.
    pub async fn deliver_zapper_reports_once(&self, now: i64) -> Result<bool, ApiError> {
        if !crate::db::schema::present_in(&mut *self.pool.acquire().await?, THREADS_SCHEMA).await? {
            return Ok(false);
        }
        let due: Option<(String, String, String, Option<String>, i32)> = sqlx::query_as("SELECT child_workspace,command_id,state,error_code,attempts FROM zuse_rust_zapper_thread_reports WHERE due_at<=$1 ORDER BY due_at LIMIT 1")
            .bind(now)
            .fetch_optional(&self.pool)
            .await?;
        let Some((child, command, state, error, attempts)) = due else {
            return Ok(false);
        };
        let (parent, coordinator, zapper, worker, name, initial_delivery): (String, String, String, String, String, String) = sqlx::query_as("SELECT parent_workspace,coordinator_chat,zapper_id,worker_chat,name,initial_delivery FROM zuse_rust_zapper_threads WHERE child_workspace=$1")
            .bind(&child)
            .fetch_one(&self.pool)
            .await?;
        let done = || async {
            sqlx::query("DELETE FROM zuse_rust_zapper_thread_reports WHERE child_workspace=$1 AND command_id=$2")
                .bind(&child)
                .bind(&command)
                .execute(&self.pool)
                .await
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
        let reply: Option<String> = sqlx::query_scalar("SELECT turn_id FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND command_id=$2")
            .bind(&child).bind(turn).fetch_optional(&self.pool).await?.flatten();
        let delivery: Option<String> = sqlx::query_scalar("SELECT a.command_id FROM zuse_rust_task_command_actions a JOIN zuse_rust_task_command_queue q ON q.workspace_id=a.workspace_id AND q.session_id=a.session_id AND q.queue_id=a.acceptance->>'id' WHERE q.workspace_id=$1 AND q.claimed_command_id=$2 ORDER BY a.created_at LIMIT 1")
            .bind(&child).bind(turn).fetch_optional(&self.pool).await?;
        let delivery = delivery
            .as_deref()
            .or_else(|| (turn == launch_command_id(&child)).then_some(initial_delivery.as_str()))
            .unwrap_or_default();
        let body = format!(
            "Status: {state}{}\nTurn: {turn}\nDelivery: {delivery}\nReply: {}\nThe thread finished a turn on its own computer; read its reply in its conversation.",
            error.map(|e| format!(" ({e})")).unwrap_or_default(),
            reply.as_deref().unwrap_or_default()
        );
        let text = from_sender(
            &ZapperSender {
                zapper_id: zapper,
                chat_id: worker,
                name,
                avatar: None,
                person: None,
                activity: true,
            },
            &body,
        );
        let id = format!("zapper-report-{}", hash(&format!("{child}\n{command}")));
        let request = wire::Request {
            command_id: id.clone(),
            session_id: coordinator,
            action: wire::Action::Queue {
                queue_id: id.clone(),
                message_id: format!("cloud-slack-{id}-message"),
                input: wire::Input {
                    run_selection: None,
                    text,
                    attachments: vec![],
                    computer_files: vec![],
                    file_refs: vec![],
                    skill_refs: vec![],
                    annotations: vec![],
                    as_goal: false,
                },
                hold_for_turn_end: false,
            },
            wake: wire::WakePolicy::ExplicitResume,
        };
        let result = match Self::computer_access(&row) {
            Ok(access) => self
                .task_command_submit(&parent, &access, request, now)
                .await
                .map(|_| ()),
            Err(error) => Err(error),
        };
        match result {
            Ok(()) => {
                crate::slack::queue_worker_reply(
                    &self.pool,
                    &self.master,
                    &child,
                    &command,
                    &format!("cloud-slack-{id}-message"),
                    now,
                )
                .await?;
                done().await?;
            }
            // The coordinator chat or its access is gone: it can never land.
            Err(error)
                if matches!(error.status.as_u16(), 400 | 403 | 404)
                    || attempts + 1 >= MAX_ATTEMPTS =>
            {
                tracing::warn!(code = error.code, "Zapper thread report dropped");
                done().await?;
            }
            Err(error) => {
                tracing::debug!(code = error.code, "Zapper thread report deferred");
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
