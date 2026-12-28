//! When a conversation's waiting messages are tried again. What sending one
//! takes is `messages/promote.rs`.
//! Jobs survive missed in-process hints; no object or identity HTTP holds SQL locks.
use super::*;
use zuse_protocol::session_commands::SessionCommandPayload;
/// The message a conversation looks at next, while `code` holds it and no
/// person does.
async fn held_message(
    conn: &mut sqlx::PgConnection,
    workspace: &str,
    session: &str,
    code: &str,
) -> Result<Option<Value>, ApiError> {
    Ok(sqlx::query_scalar(&format!("SELECT to_jsonb(q) FROM zuse_rust_task_command_queue q WHERE q.workspace_id=$1 AND q.session_id=$2 AND q.queue_id=({}) AND $3=q.held_reason AND NOT {}", *super::super::messages::FRONT, leftovers::PERSON_HOLDS))
        .bind(workspace).bind(session).bind(code).fetch_optional(conn).await?)
}
impl RuntimeControl {
    pub(in crate::runtime) async fn enqueue_task_drain_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        session: &str,
        now: i64,
    ) -> Result<(), ApiError> {
        if !command_mode(row) {
            return Ok(());
        }
        sqlx::query("INSERT INTO zuse_rust_task_command_drains(workspace_id,session_id,revision,next_attempt_at) VALUES($1,$2,1,$3) ON CONFLICT(workspace_id,session_id) DO UPDATE SET revision=zuse_rust_task_command_drains.revision+1,next_attempt_at=EXCLUDED.next_attempt_at,last_error=NULL")
            .bind(required(row,"workspace_id")?).bind(session).bind(now).execute(&mut **tx).await?;
        Ok(())
    }
    /// The computer can take more now (its runtime update committed, or a
    /// recreation finished): every conversation with queued messages tries
    /// again at once instead of at its next retry.
    pub(in crate::runtime) async fn resume_waiting_queues_tx(
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        now: i64,
    ) -> Result<(), ApiError> {
        if !command_mode(row) {
            return Ok(());
        }
        sqlx::query("INSERT INTO zuse_rust_task_command_drains(workspace_id,session_id,revision,next_attempt_at) SELECT DISTINCT workspace_id,session_id,1,$2::bigint FROM zuse_rust_task_command_queue WHERE workspace_id=$1 AND state='queued' ON CONFLICT(workspace_id,session_id) DO UPDATE SET revision=zuse_rust_task_command_drains.revision+1,next_attempt_at=EXCLUDED.next_attempt_at")
            .bind(required(row, "workspace_id")?).bind(now).execute(&mut **tx).await?;
        Ok(())
    }
    /// Messages sealed for this computer that it has not begun are looked at
    /// again at `at` (`messages/wake.rs`), unless their conversation is
    /// looked at already.
    pub(in crate::runtime) async fn watch_sealed_tx(
        tx: &mut Transaction<'_, Postgres>,
        workspace: &str,
        at: i64,
    ) -> Result<(), ApiError> {
        sqlx::query(&format!("INSERT INTO zuse_rust_task_command_drains(workspace_id,session_id,revision,next_attempt_at) SELECT DISTINCT q.workspace_id,q.session_id,1,$2::bigint FROM zuse_rust_task_command_queue q WHERE q.workspace_id=$1 AND {} ON CONFLICT(workspace_id,session_id) DO NOTHING", super::super::messages::wake::SEALED))
            .bind(workspace).bind(at).execute(&mut **tx).await?;
        Ok(())
    }
    pub(in crate::runtime) fn notify_task_drain(&self) {
        let _ = self.mailbox_changes.send(std::sync::Arc::from(""));
        super::super::lifecycle::wakeup::send();
    }
    pub(in crate::runtime) async fn queued_run_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        session: &str,
        message: &str,
        input: &wire::Input,
    ) -> Result<SessionCommandPayload, ApiError> {
        validation::input(input)?;
        if input.as_goal {
            return Err(error("cloud_task_queue_goal_execution_unavailable"));
        }
        if input.skill_refs.iter().any(|s| !validation::relative(s)) {
            return Err(error("cloud_task_queue_relative_reference_required"));
        }
        let chat = self
            .task_registered_session_tx(tx, row, session)
            .await?
            .ok_or_else(|| error("cloud_task_session_not_registered"))?;
        let saved_config = &chat["chat"]["config"];
        let selected_config = input
            .run_selection
            .as_ref()
            .map(serde_json::to_value)
            .transpose()
            .map_err(|_| error("cloud_task_queue_selection_invalid"))?;
        let mut config = selected_config.unwrap_or_else(|| saved_config.clone());
        // A message that waited runs on the account the conversation is on
        // now, not on the one it was queued with.
        if config["harness"] == saved_config["harness"]
            && let Some(account) = saved_config["modelOptions"]
                .as_object()
                .and_then(zuse_protocol::cloud_account)
        {
            if !config["modelOptions"].is_object() {
                config["modelOptions"] = json!({});
            }
            config["modelOptions"][zuse_protocol::AGENT_ACCOUNT_OPTION] = json!(account);
        }
        // A message that names no settings runs on the conversation's, access
        // and plan mode included.
        let follows = input.run_selection.is_none();
        let plan = input
            .run_selection
            .as_ref()
            .map_or(follows && saved_config["plan"] == true, |v| {
                v.plan == Some(true)
            });
        let (policy, _) = self.task_policy_tx(tx, row).await?;
        let (default_sandbox, _) = launch_sandbox(&policy.runtime_mode);
        let sandbox = input
            .run_selection
            .as_ref()
            .map(|v| serde_json::to_value(v.sandbox).unwrap_or(Value::Null))
            .or_else(|| follows.then(|| saved_config["sandbox"].clone()))
            .unwrap_or(json!(default_sandbox));
        let auto = sandbox == "danger-full-access";
        let mut prompt = input.text.clone();
        if !input.file_refs.is_empty()
            || !input.skill_refs.is_empty()
            || !input.annotations.is_empty()
        {
            prompt.push_str(
                "\n\nUser-supplied task context (paths are relative to this checkout):\n",
            );
            prompt.push_str(&json!({"fileRefs":input.file_refs,"skillRefs":input.skill_refs,"annotations":input.annotations}).to_string());
        }
        if prompt.len() > wire::MAX_TEXT_BYTES {
            return Err(error("cloud_task_input_too_large"));
        }
        // Files uploaded straight to the computer run as their paths there;
        // the computer checks each is one of its own uploads.
        serde_json::from_value(json!({"kind":"run","messageId":message,"request":{"prompt":prompt,"harness":config["harness"],"model":config["model"],"reasoning":config["reasoning"],"modelOptions":config.get("modelOptions").cloned().unwrap_or(json!({})),"cwd":".","sandbox":sandbox,"autoApprove":auto,"plan":plan,"resume":null,"worktree":null,"mcp":null,"attachments":input.computer_files}})).map_err(|_|error("cloud_task_session_config_invalid"))
    }
    pub(in crate::runtime) fn open_queue_input(
        &self,
        workspace: &Value,
        session: &str,
        item: &Value,
    ) -> Result<wire::Input, ApiError> {
        let text = self
            .master
            .open_api(
                &context(
                    required(workspace, "account_id")?,
                    required(workspace, "workspace_id")?,
                    session,
                    "queue",
                    required(item, "queue_id")?,
                ),
                required(item, "ciphertext")?,
            )
            .map_err(ApiError::unavailable_because(
                "cloud_task_queue_unavailable",
            ))?;
        serde_json::from_slice(&text).map_err(ApiError::unavailable_because(
            "cloud_task_queue_unavailable",
        ))
    }
    /// One bounded ordinary-worker action. The cached catalog probe keeps old
    /// schemas from parsing optional-table queries without disabling ongoing
    /// delivery when the new-task creation rollout is paused.
    pub async fn work_task_drain_once(&self, now: i64) -> Result<bool, ApiError> {
        if !self.task_command_delivery_available().await? {
            return Ok(false);
        }
        let job:Option<Value>=sqlx::query_scalar("SELECT to_jsonb(d) FROM zuse_rust_task_command_drains d WHERE next_attempt_at<=$1 ORDER BY next_attempt_at,workspace_id,session_id LIMIT 1").bind(now).fetch_optional(&self.pool).await?;
        let Some(job) = job else { return Ok(false) };
        self.run_task_drain_job(job, now).await
    }
    /// [`Self::work_task_drain_once`] for one computer's due job only.
    #[cfg(test)]
    pub(in crate::runtime) async fn work_task_drain_for(
        &self,
        workspace: &str,
        now: i64,
    ) -> Result<bool, ApiError> {
        let job:Option<Value>=sqlx::query_scalar("SELECT to_jsonb(d) FROM zuse_rust_task_command_drains d WHERE workspace_id=$1 AND next_attempt_at<=$2 ORDER BY next_attempt_at,session_id LIMIT 1").bind(workspace).bind(now).fetch_optional(&self.pool).await?;
        let Some(job) = job else { return Ok(false) };
        self.run_task_drain_job(job, now).await
    }
    async fn run_task_drain_job(&self, job: Value, now: i64) -> Result<bool, ApiError> {
        if let Err(refused) = self.promote_next(&job, now).await {
            self.not_sent(&job, refused.code, now).await?;
        }
        Ok(true)
    }
    /// The conversation's first waiting message could not be sent: `code`
    /// holds it, and the job tries again. A code a person can do something
    /// about is shown and holds it for as long as that takes. Any other is the
    /// server's own trouble: it is logged each time, and a message it holds
    /// for [`leftovers::GIVES_UP_MS`] ends as not started, with Retry.
    async fn not_sent(&self, job: &Value, code: &'static str, now: i64) -> Result<(), ApiError> {
        use super::super::messages::{held, reference, transitions};
        let (id, session) = (required(job, "workspace_id")?, required(job, "session_id")?);
        let mut conn = self.pool.acquire().await?;
        transitions::hold_first_tx(&mut conn, id, session, Some(code), now).await?;
        sqlx::query("UPDATE zuse_rust_task_command_drains SET next_attempt_at=$4,last_error=$5 WHERE workspace_id=$1 AND session_id=$2 AND revision=$3").bind(id).bind(session).bind(job["revision"].as_i64().unwrap_or(0)).bind(now+30_000).bind(held::queue_error(code)).execute(&mut *conn).await?;
        if held::listed(code) {
            return Ok(());
        }
        let Some(message) = held_message(&mut conn, id, session, code).await? else {
            return Ok(());
        };
        drop(conn);
        let message_id = required(&message, "message_id")?;
        let since = message["updated_at"].as_i64().unwrap_or(now);
        tracing::warn!(workspace = %id, session = %session, message_id = %message_id, "ref" = %reference(message_id), code, waited_ms = now - since, "Message can't be sent, trying again");
        if since > now - leftovers::GIVES_UP_MS {
            return Ok(());
        }
        let mut tx = self.pool.begin().await?;
        let (row, _, _) = locked_workspace_with(&mut tx, id, WorkspaceLock::Command).await?;
        // Sent, edited or held for something else since: it goes on as that.
        if held_message(&mut tx, id, session, code).await?.as_ref() != Some(&message) {
            return Ok(());
        }
        self.gives_up_tx(&mut tx, &row, session, &message, now)
            .await?;
        self.enqueue_task_drain_tx(&mut tx, &row, session, now)
            .await?;
        tx.commit().await?;
        self.notify_task_drain();
        Ok(())
    }
    /// Immediate best effort dispatch is bounded independently of provider work.
    /// Losing a process or semaphore slot leaves the committed job for workers.
    pub(crate) fn dispatch_task_drain(
        self: &std::sync::Arc<Self>,
        workspace: &str,
        session: Option<&str>,
    ) {
        if self.task_command_schema_ready.get() == Some(&false) {
            return;
        }
        static SLOTS: std::sync::OnceLock<std::sync::Arc<tokio::sync::Semaphore>> =
            std::sync::OnceLock::new();
        let Ok(permit) = SLOTS
            .get_or_init(|| std::sync::Arc::new(tokio::sync::Semaphore::new(32)))
            .clone()
            .try_acquire_owned()
        else {
            return;
        };
        let control = self.clone();
        let workspace = workspace.to_owned();
        let session = session.map(str::to_owned);
        tokio::spawn(async move {
            let _permit = permit;
            let now = chrono::Utc::now().timestamp_millis();
            let result=async{
                if !control.task_command_delivery_available().await?{return Ok(());}
                let job:Option<Value>=sqlx::query_scalar("SELECT to_jsonb(d) FROM zuse_rust_task_command_drains d WHERE workspace_id=$1 AND ($2::text IS NULL OR session_id=$2) AND next_attempt_at<=$3 ORDER BY next_attempt_at,session_id LIMIT 1").bind(workspace).bind(session).bind(now).fetch_optional(&control.pool).await?;
                if let Some(job)=job{control.run_task_drain_job(job,now).await?;}
                Ok::<(),ApiError>(())
            }.await;
            if let Err(error) = result {
                tracing::warn!(
                    code = error.code,
                    "Direct task drain deferred to durable worker"
                );
            }
        });
    }
}
