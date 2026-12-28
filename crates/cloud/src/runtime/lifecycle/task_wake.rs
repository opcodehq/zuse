//! Explicit command wake shares the command transaction. No network/provider
//! operation runs under locks, no new allocation (a stopped first
//! start is asked for again under its own operation) and no automatic Git changes.
//!
//! A send is never refused because of what the computer is doing: the
//! message is already admitted (it waits for its runtime) and the wake only
//! decides how the computer gets to a runtime that can take it.
use super::*;
use crate::runtime::allocation::rejection;
/// Workspace config key: the lifecycle's note that a wake was asked for while
/// this pause was in flight. The wake rule (`messages/wake.rs`) does not need
/// it: it looks at what waits when the pause completes. It stays for an
/// answer sent meanwhile.
const WAKE_AFTER_PAUSE: &str = "rustWakeAfterPause";
impl RuntimeControl {
    /// Caller retains control-owner SHARE and workspace command lock and has
    /// checked fresh actor/sharing authority before admitting this command.
    pub(in crate::runtime) async fn task_command_wake_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        actor: &str,
        command: &str,
        now: i64,
    ) -> Result<Value, ApiError> {
        let id = required(row, "workspace_id")?;
        if deleted(row) || super::super::recreation::leases_blocked(row) {
            return Err(ApiError::conflict("cloud_workspace_unavailable"));
        }
        // A restart (Retry or Restart) brings this computer back up itself.
        if super::super::repair::leases_blocked(row) {
            require_resume_capacity(self.staging_candidate.as_deref(), tx, row, now).await?;
            return Ok(json!({"state":"restarting"}));
        }
        // A first start that stopped has nobody working on it: the message
        // asks for it again (what Retry does).
        if rejection::stopped(row) {
            require_resume_capacity(self.staging_candidate.as_deref(), tx, row, now).await?;
            self.retry_allocation_tx(tx, row, actor, &format!("task-send:{}", hash(command)), now)
                .await?;
            return Ok(json!({"state":"restarting"}));
        }
        // Already allocated/starting work is never reallocated by a follow-up.
        if row["desired_state"] == "ready"
            && matches!(
                row["state"].as_str(),
                Some("ready" | "queued" | "provisioning" | "starting")
            )
        {
            require_resume_capacity(self.staging_candidate.as_deref(), tx, row, now).await?;
            return Ok(json!({"state":if row["state"]=="ready"{"ready"}else{"starting"}}));
        }
        // First setup running or failed: the message waits for setup to
        // finish. A setup that failed only because GitHub was unreachable is
        // restarted at once (what Retry does); any other failure keeps its
        // Retry for the user.
        if row["desired_state"] == "ready" && row["state"] == "setup" {
            require_resume_capacity(self.staging_candidate.as_deref(), tx, row, now).await?;
            if Self::setup_network_failure(row) {
                let generation = row["request_config"]["runtimeGeneration"]
                    .as_i64()
                    .filter(|g| *g > 0)
                    .ok_or_else(|| ApiError::conflict("cloud_lifecycle_generation_invalid"))?;
                let mut attempt = sqlx::Acquire::begin(&mut **tx).await?;
                match self
                    .start_runtime_repair_tx(
                        &mut attempt,
                        row,
                        generation,
                        actor,
                        &format!("task-send:{}", hash(command)),
                        now,
                    )
                    .await
                {
                    Ok(_) => {
                        attempt.commit().await?;
                        return Ok(json!({"state":"restarting"}));
                    }
                    Err(error) => {
                        attempt.rollback().await?;
                        tracing::info!(workspace = %id, code = error.code, "Message waits for setup Retry");
                    }
                }
            }
            return Ok(json!({"state":"setup"}));
        }
        // A pause in flight (idle timer, Pause, backstop) is not cancelled
        // halfway through quiescence; the computer wakes once it completes.
        if row["state"] == "pausing"
            && row["desired_state"] == "paused"
            && row["request_config"]["rustLifecycleOperation"]["action"] == "pause"
            && row["request_config"]["rustLifecycleOperation"]["id"].is_string()
        {
            require_resume_capacity(self.staging_candidate.as_deref(), tx, row, now).await?;
            let intent = json!({
                "pauseOperationId": row["request_config"]["rustLifecycleOperation"]["id"],
                "commandKey": format!("task-wake:{}", hash(command)),
                "at": now,
            });
            sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,ARRAY[$3::text],$2::jsonb),revision=revision+1,updated_at=GREATEST(updated_at+1,$4) WHERE workspace_id=$1")
                .bind(id).bind(intent).bind(WAKE_AFTER_PAUSE).bind(now).execute(&mut **tx).await?;
            return Ok(json!({"state":"waking-after-pause"}));
        }
        if row["state"] != "paused" || row["desired_state"] != "paused" {
            return Err(ApiError::conflict("cloud_lifecycle_transition_unavailable"));
        }
        self.start_task_wake_tx(tx, row, &format!("task-wake:{}", hash(command)), now)
            .await
    }
    /// Wake a paused computer for queued messages, in the caller's
    /// transaction. Same rule as the Resume button: a resume that could not
    /// start the computer may simply be tried again.
    pub(in crate::runtime) async fn start_task_wake_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        wake_key: &str,
        now: i64,
    ) -> Result<Value, ApiError> {
        let id = required(row, "workspace_id")?;
        let config = &row["request_config"];
        if !storage_enrolled(row)
            || !config["rustStorageEnrollment"]["capabilities"]
                .as_array()
                .is_some_and(|caps| caps.iter().any(|v| v == CAPABILITY))
        {
            return Err(ApiError::conflict(
                "cloud_lifecycle_runtime_update_required",
            ));
        }
        if config["rustNativeTranscriptEnabled"] == true {
            if self.transcript_objects.is_none() {
                return Err(ApiError::unavailable("cloud_transcript_store_unavailable"));
            }
            if !config["rustStorageEnrollment"]["capabilities"]
                .as_array()
                .is_some_and(|caps| caps.iter().any(|v| v == "rust-transcript-projection-v1"))
            {
                return Err(ApiError::conflict(
                    "cloud_lifecycle_runtime_update_required",
                ));
            }
        }
        let previous = current(tx, row).await?;
        let retry_failed_resume = failed_resume_code(tx, row, &previous)
            .await?
            .is_some_and(|code| resume_failure_terminal(&code));
        if previous["phase"] != "paused" && !retry_failed_resume {
            return Err(ApiError::conflict("cloud_lifecycle_quiescence_required"));
        }
        require_resume_capacity(self.staging_candidate.as_deref(), tx, row, now).await?;
        let generation = config["runtimeGeneration"]
            .as_i64()
            .filter(|g| *g > 0)
            .ok_or_else(|| ApiError::conflict("cloud_lifecycle_generation_invalid"))?;
        let operation = uuid::Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO zuse_rust_lifecycle_operations(operation_id,workspace_id,command_id,generation,source_machine_id,storage_incarnation_id,action,phase,created_at,updated_at) VALUES($1,$2,$3,$4,$5,$6,'resume','waking',$7,$7)")
            .bind(&operation).bind(id).bind(wake_key).bind(generation).bind(required(row,"provider_sandbox_id")?).bind(required(&config["rustRuntimeStorage"],"storageIncarnationId")?).bind(now).execute(&mut **tx).await?;
        let mut updated = config.clone();
        if let Some(map) = updated.as_object_mut() {
            map.remove(WAKE_AFTER_PAUSE);
        }
        progress(&mut updated, &operation, Action::Resume, "waking");
        sqlx::query("UPDATE api_cloud_workspaces SET state='provisioning',desired_state='ready',status_code='resume-waking',request_config=$2,revision=revision+1,updated_at=GREATEST(updated_at+1,$3),next_action_at=$3 WHERE workspace_id=$1")
            .bind(id).bind(updated).bind(now).execute(&mut **tx).await?;
        let job = jobs::enqueue(
            tx,
            &format!("lifecycle:{operation}"),
            JOB_KIND,
            id,
            generation,
            &json!({"operationId":operation}),
            now,
        )
        .await?;
        sqlx::query("UPDATE zuse_rust_jobs SET max_attempts=120 WHERE job_id=$1")
            .bind(job)
            .execute(&mut **tx)
            .await?;
        Ok(json!({"state":"waking","operationId":operation}))
    }
    /// `pause` completed, in this transaction. Messages that came while it ran
    /// wake the computer by the one rule (`messages/wake.rs`). An answer that
    /// came meanwhile is not a message: it left [`WAKE_AFTER_PAUSE`], and gets
    /// its wake here. Never fails the pause: a wake that can't start leaves
    /// what waits waiting, and the drain asks the rule again.
    pub(in crate::runtime) async fn wake_when_paused_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        id: &str,
        pause: &str,
        now: i64,
    ) -> Result<bool, ApiError> {
        let row: Value =
            crate::db::chat_row::one(&mut **tx, id, None, crate::db::chat_row::Lock::None).await?;
        // A sleep the server forced: now that the computer sleeps, whatever
        // it still held is over (`force_sleep_tx` settled at once the turns of
        // a runtime that was gone; one that was there was asked to stop
        // first). The retry rule sends again what had done nothing; the wake
        // rule below decides whether the computer starts for it.
        let forced: bool = crate::runtime::task_commands::command_mode(&row)
            && sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_lifecycle_operations WHERE workspace_id=$1 AND operation_id=$2 AND starts_with(command_id,$3))")
                .bind(id).bind(pause).bind(super::backstop::FORCED).fetch_one(&mut **tx).await?;
        if forced {
            use crate::runtime::messages::transitions::Lost;
            let lost =
                super::backstop::settle_lost_turns_tx(tx, &row, Lost::ForcedAsleep, now).await?;
            self.ended_tx(tx, &row, &lost, now).await?;
        }
        let wake = self.evaluate_tx(tx, &row, now).await?;
        if wake.started() {
            return Ok(true);
        }
        let intent = &row["request_config"][WAKE_AFTER_PAUSE];
        if intent.is_null() {
            return Ok(false);
        }
        let mut woke = false;
        if wake == crate::runtime::messages::wake::Wake::NotWanted
            && intent["pauseOperationId"] == pause
            && row["state"] == "paused"
            && row["desired_state"] == "paused"
            && !deleted(&row)
        {
            let key = intent["commandKey"]
                .as_str()
                .unwrap_or("task-wake:after-pause")
                .to_owned();
            let mut attempt = sqlx::Acquire::begin(&mut **tx).await?;
            match self.start_task_wake_tx(&mut attempt, &row, &key, now).await {
                Ok(_) => {
                    attempt.commit().await?;
                    woke = true;
                }
                Err(error) => {
                    attempt.rollback().await?;
                    tracing::warn!(workspace = %id, code = error.code, "Computer paused with an answer waiting; it could not wake");
                }
            }
        }
        if !woke {
            sqlx::query("UPDATE api_cloud_workspaces SET request_config=request_config-$2::text WHERE workspace_id=$1")
                .bind(id).bind(WAKE_AFTER_PAUSE).execute(&mut **tx).await?;
        }
        Ok(woke)
    }
}
