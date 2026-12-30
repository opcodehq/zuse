//! Durable retained-machine lifecycle. No expiry path can destroy a machine.
use super::*;
use crate::providers::contract::{DesiredState, OperationState, ProviderOperation};
use crate::{
    access::Access,
    jobs,
    providers::{Machine, MachineState, ProviderError},
};
use async_trait::async_trait;
use zuse_protocol::cloud_lifecycle::{Action, CAPABILITY, Directive, RuntimeRequest};
mod admission_intent;
mod authority_connection;
pub mod backstop;
pub(super) mod finished_threads;
pub mod idle;
pub mod liveness;
mod locking;
pub(super) mod memory_authority;
mod memory_recovery;
mod reconciliation_pause;
pub mod scheduling;
pub mod stale;
pub mod wakeup;
pub(super) use memory_recovery::{memory_recovery_for, valid_memory_recovery};
pub(super) use reconciliation_pause::PauseAdmission;
#[cfg(test)]
mod resume_capacity_tests;
mod task_wake;
mod worker;

pub const MIGRATION: &str = include_str!("../../migrations/0005_lifecycle.sql");
pub const JOB_KIND: &str = "workspace-lifecycle";
/// Who asks for a lifecycle action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum By {
    /// A person, or an agent acting as one, with their access to the chat.
    Person,
    /// A workspace administrator's cleanup.
    Administrator,
    /// The server itself, for an Intern's finished thread
    /// ([`finished_threads`]). It has no access to check.
    Server,
}
/// Internal seam: the only production adapter is
/// [`crate::runtime::provider::RuntimeProvider`], which translates these calls
/// onto [`crate::providers::contract::Provider`]. Public only so the crate's
/// integration tests can fake it.
#[async_trait]
pub trait RetainedProvider: Send + Sync {
    async fn retained_launch_ready(&self, _id: &str) -> Result<bool, ProviderError> {
        Ok(true)
    }
    /// Separate, opt-in owned start after hydration; never repairs an old image.
    async fn bootstrap_retained_runtime(
        &self,
        _request: &crate::managed_bases::bootstrap::Request,
    ) -> Result<bool, ProviderError> {
        Err(ProviderError::Rejected)
    }
    /// The provider this adapter talks to; jobs whose workspace names another
    /// provider are fenced. No default: no adapter may silently claim one.
    fn provider_id(&self) -> &'static str;
    async fn inspect_retained(&self, id: &str) -> Result<Option<Machine>, ProviderError>;
    async fn pause_retained(&self, id: &str) -> Result<(), ProviderError>;
    /// Whether a machine in `state` has finished this adapter's sleep (a
    /// memory sleep when the flag is set). See `Provider::completes_sleep`.
    fn completes_sleep(&self, state: &MachineState, _memory: bool) -> bool {
        crate::providers::contract::asleep_state(state)
    }
    async fn wake_retained(&self, id: &str, state: &MachineState) -> Result<(), ProviderError>;
    async fn sleep_receipt(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        self.pause_retained(id).await?;
        Ok(ProviderOperation {
            resource_id: id.into(),
            operation_id: None,
            desired: DesiredState::Sleeping,
        })
    }
    async fn memory_sleep_receipt(&self, _id: &str) -> Result<ProviderOperation, ProviderError> {
        Err(ProviderError::Rejected)
    }
    async fn memory_receipt_state(
        &self,
        _receipt: &ProviderOperation,
    ) -> Result<OperationState, ProviderError> {
        Err(ProviderError::Rejected)
    }
    async fn wake_receipt(
        &self,
        id: &str,
        state: &MachineState,
    ) -> Result<ProviderOperation, ProviderError> {
        self.wake_retained(id, state).await?;
        Ok(ProviderOperation {
            resource_id: id.into(),
            operation_id: None,
            desired: DesiredState::Running,
        })
    }
    async fn receipt_state(
        &self,
        receipt: &ProviderOperation,
    ) -> Result<OperationState, ProviderError> {
        crate::providers::contract::inspected_by(
            receipt,
            crate::providers::contract::Inspected::NeverDeleted,
            self.inspect_retained(&receipt.resource_id),
            |state| self.completes_sleep(state, false),
        )
        .await
    }
    async fn launch_retained(
        &self,
        directive: &Directive,
        workspace: &str,
        api: &str,
    ) -> Result<(), ProviderError>;
    /// [`Self::launch_retained`] with its lifecycle error code. Providers that
    /// can run commands on the computer override it to roll back an in-place
    /// runtime update the image can no longer launch (`launch_repair`).
    async fn launch_retained_checked(
        &self,
        directive: &Directive,
        workspace: &str,
        api: &str,
    ) -> Result<(), ApiError> {
        self.launch_retained(directive, workspace, api)
            .await
            .map_err(provider_error)
    }
}
/// The lifecycle error for a [`super::launch_repair::launch`] failure.
pub(super) fn launch_failure(failure: super::launch_repair::LaunchFailure) -> ApiError {
    match failure {
        super::launch_repair::LaunchFailure::Provider(error) => provider_error(error),
        super::launch_repair::LaunchFailure::Incompatible => {
            ApiError::unavailable(super::launch_repair::LAUNCH_INCOMPATIBLE)
        }
    }
}
/// The retained launch command; `run_as_task` and `launcher` come from the
/// computer's [`super::machine_layout::Layout`].
pub(super) fn retained_launch_command(
    run_as_task: &str,
    launcher: &str,
    d: &Directive,
    workspace: &str,
    api: &str,
) -> String {
    fn q(v: &str) -> String {
        format!("'{}'", v.replace('\'', "'\\''"))
    }
    format!(
        "{run_as_task} ZUSE_RUNTIME_RETAINED=true ZUSE_CLOUD_WORKSPACE_ID={} ZUSE_API_URL={} ZUSE_RUNTIME_GENERATION={} ZUSE_STORAGE_INCARNATION_ID={} ZUSE_RUNTIME_RESUME_OPERATION_ID={} {launcher}",
        q(workspace),
        q(api),
        d.generation,
        q(&d.storage_incarnation_id),
        q(&d.operation_id)
    )
}
fn provider_error(_: ProviderError) -> ApiError {
    ApiError::unavailable("cloud_retained_provider_failed")
}
/// A computer with nothing to capture: its storage was never committed (no
/// enrollment, or a startup binding still only prepared), no agent session
/// ever recorded state, and no archive, restore or repair owns it. An archive
/// of it keeps only the chat. A computer whose storage committed once is never
/// this, even if a later generation has not re-enrolled yet: its disk may hold
/// work.
pub(super) fn nothing_to_capture(row: &Value) -> bool {
    let config = &row["request_config"];
    let storage = &config["rustStorageEnrollment"];
    !deleted(row)
        && config["runtimeRpcProtocol"] == zuse_protocol::cloud_gateway::RUST_RPC
        && (storage.is_null()
            || (storage["phase"] == "prepared" && storage["committedAt"].is_null()))
        && !config["sessionHeadVersion"].is_number()
        && config["recoveryArchive"].is_null()
        && config["rustRecoveryRestore"].is_null()
        && !super::repair::leases_blocked(row)
}
/// An archive whose computer was retired with nothing to capture: there is no
/// machine or backup to bring back, only the archived chat.
fn empty_archive(row: &Value) -> bool {
    row["state"] == "archived"
        && row["desired_state"] == "archived"
        && row["provider_sandbox_id"].is_null()
        && row["request_config"]["recoveryArchive"].is_null()
        && !storage_enrolled(row)
}
/// Archiving a computer still in its first setup ends that setup: its
/// allocation job stops (no more preparation-hold rechecks or start retries)
/// and any turn its early agent recorded is settled as lost, since the
/// computer is slept without guest quiescence.
async fn settle_setup_for_archive(
    tx: &mut Transaction<'_, Postgres>,
    row: &Value,
    now: i64,
) -> Result<Vec<String>, ApiError> {
    let id = required(row, "workspace_id")?;
    sqlx::query("UPDATE zuse_rust_jobs SET state='failed',last_error_code='cloud_allocation_superseded_by_archive',lease_token=NULL,lease_expires_at=NULL,updated_at=$3 WHERE kind=$2 AND resource_id=$1 AND state IN ('pending','running')")
        .bind(id).bind(super::allocation::JOB_KIND).bind(now).execute(&mut **tx).await?;
    backstop::settle_lost_turns_tx(
        tx,
        row,
        crate::runtime::messages::transitions::Lost::ProcessGone,
        now,
    )
    .await
}
/// Archive is for chats; an Intern's computer goes with its Intern instead.
fn archive_refused(row: &Value) -> bool {
    crate::store::Workspace::intern_computer(row)
}
pub(super) fn deleted(row: &Value) -> bool {
    row["desired_state"] == "deleted"
        || matches!(row["state"].as_str(), Some("deleting" | "deleted"))
        || row["request_config"]["cloudMailboxLifecyclePending"]["action"] == "delete"
        || row["request_config"]["cloudMailboxLifecycleDelivered"]["action"] == "delete"
}
fn directive(op: &Value) -> Result<Directive, ApiError> {
    Ok(Directive {
        full_shutdown: op["provider_effects"]["recreationFullShutdown"] == true,
        operation_id: required(op, "operation_id")?.into(),
        action: serde_json::from_value(op["action"].clone())
            .map_err(|_| ApiError::conflict("cloud_lifecycle_metadata_invalid"))?,
        phase: required(op, "phase")?.into(),
        generation: op["generation"].as_i64().ok_or_else(rejected)?,
        storage_incarnation_id: required(op, "storage_incarnation_id")?.into(),
        source_machine_id: required(op, "source_machine_id")?.into(),
    })
}
async fn current(tx: &mut Transaction<'_, Postgres>, row: &Value) -> Result<Value, ApiError> {
    let op:Option<Value>=sqlx::query_scalar("SELECT to_jsonb(o) FROM zuse_rust_lifecycle_operations o WHERE operation_id=$1 AND workspace_id=$2 FOR UPDATE")
        .bind(row["request_config"]["rustLifecycleOperation"]["id"].as_str()).bind(required(row,"workspace_id")?).fetch_optional(&mut **tx).await?;
    let op = op.ok_or_else(|| ApiError::conflict("cloud_lifecycle_operation_missing"))?;
    validate_current(row, &op)?;
    Ok(op)
}
/// The failure code of the job that ended `op`, when `op` is a resume whose
/// job failed (it settled the computer as paused without a completed pause).
pub(super) async fn failed_resume_code(
    tx: &mut Transaction<'_, Postgres>,
    row: &Value,
    op: &Value,
) -> Result<Option<String>, ApiError> {
    if op["action"] != "resume" {
        return Ok(None);
    }
    Ok(sqlx::query_scalar("SELECT last_error_code FROM zuse_rust_jobs WHERE kind=$1 AND resource_id=$2 AND resource_generation=$3 AND state='failed' AND payload->>'operationId'=$4 ORDER BY updated_at DESC LIMIT 1")
        .bind(JOB_KIND).bind(required(row,"workspace_id")?).bind(op["generation"].as_i64()).bind(op["operation_id"].as_str())
        .fetch_optional(&mut **tx).await?.flatten())
}
fn validate_current(row: &Value, op: &Value) -> Result<(), ApiError> {
    if op["generation"] != row["request_config"]["runtimeGeneration"]
        || op["source_machine_id"] != row["provider_sandbox_id"]
        || op["storage_incarnation_id"]
            != row["request_config"]["rustRuntimeStorage"]["storageIncarnationId"]
        || deleted(row)
    {
        return Err(ApiError::conflict("cloud_lifecycle_fenced"));
    }
    Ok(())
}
fn progress(config: &mut Value, id: &str, action: Action, phase: &str) {
    let prior = &config["rustLifecycleOperation"];
    let reason = (prior["id"] == id)
        .then(|| prior["reason"].as_str().map(str::to_owned))
        .flatten();
    config["rustLifecycleOperation"] = json!({"id":id,"action":action,"phase":phase});
    if let Some(reason) = reason {
        config["rustLifecycleOperation"]["reason"] = json!(reason);
    }
}
async fn phase(
    tx: &mut Transaction<'_, Postgres>,
    row: &Value,
    op: &Value,
    next: &str,
    now: i64,
) -> Result<(), ApiError> {
    let d = directive(op)?;
    let mut config = row["request_config"].clone();
    progress(&mut config, &d.operation_id, d.action, next);
    sqlx::query(
        "UPDATE zuse_rust_lifecycle_operations SET phase=$2,updated_at=$3,provider_effects=jsonb_set(provider_effects,'{timings}',jsonb_build_object($2::text,$3::bigint)||COALESCE(provider_effects->'timings','{}'::jsonb)) WHERE operation_id=$1",
    )
    .bind(&d.operation_id)
    .bind(next)
    .bind(now)
    .execute(&mut **tx)
    .await?;
    sqlx::query("UPDATE api_cloud_workspaces SET request_config=$2,revision=revision+1,updated_at=GREATEST(updated_at+1,$3) WHERE workspace_id=$1").bind(required(row,"workspace_id")?).bind(config).bind(now).execute(&mut **tx).await?;
    Ok(())
}
impl RuntimeControl {
    pub async fn lifecycle_ready(&self) -> Result<(), ApiError> {
        let ready: bool =
            sqlx::query_scalar("SELECT to_regclass('zuse_rust_lifecycle_operations') IS NOT NULL")
                .fetch_one(&self.pool)
                .await?;
        if !ready {
            return Err(ApiError::unavailable("cloud_lifecycle_schema_not_ready"));
        }
        Ok(())
    }
    pub async fn lifecycle_action(
        &self,
        id: &str,
        access: &Access,
        action: Action,
        command: Option<&str>,
        now: i64,
    ) -> Result<Value, ApiError> {
        self.lifecycle_action_with_retry(id, access, action, command, now, By::Person)
            .await
    }
    /// Administrative cleanup returns no private task projection.
    pub async fn administrative_lifecycle_action(
        &self,
        id: &str,
        access: &Access,
        action: Action,
        command: Option<&str>,
        now: i64,
    ) -> Result<Value, ApiError> {
        access.require_workspace_administration()?;
        if !matches!(action, Action::Pause | Action::Archive) {
            return Err(ApiError::forbidden("workspace_cleanup_only"));
        }
        self.lifecycle_action_authorized(id, access, action, command, now, By::Administrator)
            .await?;
        Ok(json!({"resourceId":id,"requestedAction":action.as_str(),"accepted":true}))
    }
    async fn lifecycle_action_with_retry(
        &self,
        id: &str,
        access: &Access,
        action: Action,
        command: Option<&str>,
        now: i64,
        by: By,
    ) -> Result<Value, ApiError> {
        let command = command
            .map(str::to_owned)
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        match self
            .lifecycle_action_authorized(id, access, action, Some(&command), now, by)
            .await
        {
            Err(error) if error.code == super::deletion::ARCHIVE_STATE_CHANGED => {
                self.lifecycle_action_authorized(id, access, action, Some(&command), now, by)
                    .await
            }
            result => result,
        }
    }
    async fn lifecycle_action_authorized(
        &self,
        id: &str,
        access: &Access,
        action: Action,
        command: Option<&str>,
        now: i64,
        by: By,
    ) -> Result<Value, ApiError> {
        if command.is_some_and(|s| s.is_empty() || s.len() > 512 || s.chars().any(char::is_control))
        {
            return Err(ApiError::bad_request("invalid_lifecycle_command_id"));
        }
        let command = command
            .map(str::to_owned)
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        if action == Action::Resume {
            self.require_workspace_plan(&access.owner_id, now).await?;
        }
        if by == By::Person {
            self.scope_admission(access).await?;
            self.scope_access(id, Some(&access.actor.account_id), true)
                .await?;
        }
        let mut tx = self.pool.begin().await?;
        // Restore admission advances ownership; take its exclusive lock before the workspace row.
        let (row, generation, _) = locking::workspace(&mut tx, id, true).await?;
        if row["account_id"] != access.owner_id {
            return Err(ApiError::not_found("cloud_workspace_not_found"));
        }
        if by == By::Administrator {
            crate::access::WorkspaceChat::from_row(&row)?
                .authorize(access, crate::access::ChatOperation::AdminCleanup)?;
        }
        if by == By::Person
            && access.workspace_permission(&access.owner_id, &row["request_config"])?
                != crate::access::Permission::Edit
        {
            return Err(ApiError::forbidden("workspace_access_denied"));
        }
        // Sleep and wake follow Edit so a teammate can continue a shared chat;
        // archiving a shared chat stays with its creator.
        if by == By::Person && matches!(action, Action::Archive | Action::Unarchive) {
            access.require_workspace_creator(&access.owner_id, &row["request_config"])?;
        }
        // An Intern's computer lives and goes with its Intern: it sleeps and
        // wakes, and deleting the Intern deletes it, but it is no chat to archive.
        if by != By::Administrator && action == Action::Archive && archive_refused(&row) {
            return Err(ApiError::conflict("zapper_computer_not_archivable"));
        }
        if super::recreation::leases_blocked(&row) {
            return Err(ApiError::conflict("computer_recreation_in_progress"));
        }
        // Something may have woken the thread since the server looked.
        if by == By::Server
            && action == Action::Archive
            && !finished_threads::finished_tx(&mut tx, id, now).await?
        {
            return Err(ApiError::conflict(finished_threads::IN_USE));
        }
        // A computer whose storage never committed (a first start, stuck or
        // failed, or one that enrolled but never connected) has nothing to
        // capture, and Archive must always work. Archiving it cancels the
        // start and deletes its machine exactly as Delete does, but the chat,
        // its messages and its transcript stay, archived. A replay after that
        // began (or of a Delete) returns the same retirement.
        if action == Action::Archive {
            if row["request_config"]["rustDeleteOperation"].is_object() {
                tx.rollback().await?;
                return self
                    .retire_workspace(
                        id,
                        access,
                        Some(&command),
                        now,
                        super::deletion::Retire::Archive,
                        by != By::Person,
                    )
                    .await;
            }
            if empty_archive(&row) {
                tx.commit().await?;
                return Ok(crate::store::Workspace { row }.public());
            }
            if nothing_to_capture(&row) {
                tx.rollback().await?;
                return self
                    .retire_workspace(
                        id,
                        access,
                        Some(&command),
                        now,
                        super::deletion::Retire::Archive,
                        by != By::Person,
                    )
                    .await;
            }
        }
        if action == Action::Unarchive
            && !super::task_commands::command_mode(&row)
            && !empty_archive(&row)
        {
            return Err(ApiError::conflict(super::messages::refusal::RECREATE));
        }
        if self
            .recovery_action(&mut tx, &row, action, &command, now)
            .await?
        {
            let (row, _, _) = locked_workspace(&mut tx, id).await?;
            tx.commit().await?;
            return Ok(crate::store::Workspace { row }.public());
        }
        let prior:Option<Value>=sqlx::query_scalar("SELECT to_jsonb(o) FROM zuse_rust_lifecycle_operations o WHERE workspace_id=$1 AND command_id=$2").bind(id).bind(&command).fetch_optional(&mut *tx).await?;
        if let Some(prior) = prior {
            if prior["action"] != action.as_str() {
                return Err(ApiError::conflict("cloud_lifecycle_command_id_reused"));
            }
            if !deleted(&row)
                && row["request_config"]["rustLifecycleOperation"]["id"] == prior["operation_id"]
                && prior["generation"] == generation
            {
                sqlx::query("UPDATE zuse_rust_jobs SET state='pending',attempts=0,due_at=$2,last_error_code=NULL,updated_at=$2 WHERE kind=$3 AND resource_id=$1 AND payload->>'operationId'=$4 AND state='failed'")
                    .bind(id).bind(now).bind(JOB_KIND).bind(prior["operation_id"].as_str()).execute(&mut *tx).await?;
            }
            tx.commit().await?;
            return Ok(crate::store::Workspace { row }.public());
        }
        let config = &row["request_config"];
        // Each refusal says what is actually wrong; only a runtime that lacks
        // the lifecycle capability needs an update.
        if deleted(&row) {
            return Err(ApiError::conflict("cloud_workspace_deleted"));
        }
        if super::resolver::Controller::of(&row).provider().is_none() {
            return Err(ApiError::conflict("cloud_lifecycle_provider_unsupported"));
        }
        if empty_archive(&row) {
            return Err(ApiError::conflict("cloud_archive_without_computer"));
        }
        if !storage_enrolled(&row)
            && config["runtimeRpcProtocol"] == zuse_protocol::cloud_gateway::RUST_RPC
        {
            return Err(ApiError::conflict("cloud_computer_setup_incomplete"));
        }
        if !config["rustStorageEnrollment"]["capabilities"]
            .as_array()
            .is_some_and(|a| a.iter().any(|v| v == CAPABILITY))
        {
            return Err(ApiError::conflict(
                "cloud_lifecycle_runtime_update_required",
            ));
        }
        if action == Action::Resume
            && row["desired_state"] == "ready"
            && (row["state"] == "ready"
                // First setup is already bringing the computer up (Retry
                // handles a failed one); Resume has nothing to add.
                || row["state"] == "setup"
                || (config["rustLifecycleOperation"]["action"] == "resume"
                    && matches!(row["state"].as_str(), Some("queued" | "provisioning"))))
        {
            require_resume_capacity(self.staging_candidate.as_deref(), &mut tx, &row, now).await?;
            return Ok(crate::store::Workspace { row }.public());
        }
        if config["rustNativeTranscriptEnabled"] == true {
            if self.transcript_objects.is_none() {
                return Err(ApiError::unavailable("cloud_transcript_store_unavailable"));
            }
            if !config["rustStorageEnrollment"]["capabilities"]
                .as_array()
                .is_some_and(|a| a.iter().any(|v| v == "rust-transcript-projection-v1"))
            {
                return Err(ApiError::conflict(
                    "cloud_lifecycle_runtime_update_required",
                ));
            }
        }
        let pending = config["rustLifecycleOperation"]["phase"]
            .as_str()
            .is_some_and(|p| !matches!(p, "paused" | "ready"));
        if pending {
            return Err(ApiError::conflict("cloud_lifecycle_in_progress"));
        }
        let asleep = row["state"] == "paused" || row["state"] == "archived";
        let (state, desired, start) = match action {
            Action::Unarchive if row["state"] == "archived" => ("paused", "paused", "paused"),
            Action::Archive if asleep => ("archived", "archived", "paused"),
            Action::Archive if row["state"] == "ready" => ("archiving", "archived", "quiescing"),
            // A first setup that failed or stalled after storage enrolled
            // (e.g. a checkout that never finished): nothing on it is worth a
            // guest quiescence round trip, and Archive must always work.
            Action::Archive if row["state"] == "setup" => ("archiving", "archived", "quiesced"),
            Action::Pause if row["state"] == "paused" => ("paused", "paused", "paused"),
            Action::Pause if row["state"] == "ready" => ("pausing", "paused", "quiescing"),
            Action::Resume if row["state"] == "paused" => ("provisioning", "ready", "waking"),
            _ => return Err(ApiError::conflict("cloud_lifecycle_transition_unavailable")),
        };
        if asleep {
            let previous = current(&mut tx, &row).await?;
            // A resume that could not start the computer settled it as paused
            // without a completed pause; Resume may simply try again.
            let retry_failed_resume = action == Action::Resume
                && failed_resume_code(&mut tx, &row, &previous)
                    .await?
                    .is_some_and(|code| resume_failure_terminal(&code));
            if previous["phase"] != "paused" && !retry_failed_resume {
                return Err(ApiError::conflict("cloud_lifecycle_quiescence_required"));
            }
        }
        if action == Action::Resume {
            require_resume_capacity(self.staging_candidate.as_deref(), &mut tx, &row, now).await?;
        }
        if action == Action::Archive {
            super::intern_threads::archived_tx(&mut tx, id, now).await?;
        }
        if action == Action::Archive && row["state"] == "setup" {
            let ended = settle_setup_for_archive(&mut tx, &row, now).await?;
            self.queue_intern_reports_tx(&mut tx, id, &ended, now)
                .await?;
        }
        let operation = uuid::Uuid::new_v4().to_string();
        let mut config = config.clone();
        progress(&mut config, &operation, action, start);
        let requested = if action == Action::Archive {
            Some(now)
        } else {
            row["archive_requested_at"]
                .as_i64()
                .filter(|_| action != Action::Unarchive)
        };
        let deadline = if action == Action::Archive && by == By::Server {
            // It has rested long enough: backed up and deleted right away.
            Some(now)
        } else if action == Action::Archive {
            Some(now.saturating_add(zuse_protocol::cloud::ARCHIVE_RETENTION_MS))
        } else {
            row["archive_delete_at"]
                .as_i64()
                .filter(|_| action != Action::Unarchive)
        };
        let row = if action == Action::Resume && !access.owner_id.starts_with("organization:") {
            admission_intent::persist(
                &mut tx,
                admission_intent::Intent {
                    operation: &operation,
                    command: &command,
                    row: &row,
                    generation,
                    action,
                    phase: start,
                    state,
                    desired,
                    config,
                    requested,
                    deadline,
                    now,
                },
            )
            .await?
        } else {
            sqlx::query("INSERT INTO zuse_rust_lifecycle_operations (operation_id,workspace_id,command_id,generation,source_machine_id,storage_incarnation_id,action,phase,created_at,updated_at) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$9)")
            .bind(&operation).bind(id).bind(&command).bind(generation).bind(required(&row,"provider_sandbox_id")?).bind(required(&config["rustRuntimeStorage"],"storageIncarnationId")?).bind(action.as_str()).bind(start).bind(now).execute(&mut *tx).await?;
            sqlx::query("UPDATE api_cloud_workspaces SET state=$2,desired_state=$3,status_code=$4,request_config=$5,archive_requested_at=$6,archive_delete_at=$7,revision=revision+1,updated_at=GREATEST(updated_at+1,$8),next_action_at=$8 WHERE workspace_id=$1")
            .bind(id).bind(state).bind(desired).bind(format!("{}-{start}",action.as_str())).bind(config).bind(requested).bind(deadline).bind(now).execute(&mut *tx).await?;
            if start != "paused" {
                let job = jobs::enqueue(
                    &mut tx,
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
                    .execute(&mut *tx)
                    .await?;
            }
            let (row, _, _) = locked_workspace(&mut tx, id).await?;
            row
        };
        tx.commit().await?;
        wakeup::send();
        Ok(crate::store::Workspace { row }.public())
    }
    /// May authenticate a fenced guest only for shutdown receipt delivery, never execution.
    pub async fn lifecycle_runtime(
        &self,
        id: &str,
        credential: &str,
        request: RuntimeRequest,
        now: i64,
    ) -> Result<Value, ApiError> {
        self.lifecycle_runtime_pilot(
            id,
            credential,
            request,
            now,
            env::var("ZUSE_DEPLOYMENT_ENVIRONMENT").ok().as_deref(),
            env::var("ZUSE_CLOUD_INTERNAL_CODEX_MEMORY_TRANSPORT_OWNER")
                .ok()
                .as_deref(),
        )
        .await
    }
    pub(in crate::runtime) async fn lifecycle_runtime_pilot(
        &self,
        id: &str,
        credential: &str,
        request: RuntimeRequest,
        now: i64,
        environment: Option<&str>,
        pilot_owner: Option<&str>,
    ) -> Result<Value, ApiError> {
        // Candidate validation commits before workspace locks, while the
        // personal RAM path retains one checkout across those transactions.
        let (early, mut connection) = self.runtime_authority_connection(id, &request).await?;
        let shared = connection.is_some();
        let candidate_started = std::time::Instant::now();
        let pilot_allowed = if matches!(
            &request,
            RuntimeRequest::Query | RuntimeRequest::Resumed { .. }
        ) {
            self.internal_codex_tool_observations_on(
                &early,
                environment,
                pilot_owner,
                now,
                connection.as_mut().map(|c| &mut **c),
            )
            .await
        } else {
            false
        };
        let candidate_finished = std::time::Instant::now();
        let mut tx = match connection.as_mut() {
            Some(connection) => sqlx::Connection::begin(&mut **connection).await?,
            None => self.pool.begin().await?,
        };
        let transaction_started = std::time::Instant::now();
        let (row, loaded_operation) = if shared {
            locking::workspace_operation(&mut tx, id).await?
        } else {
            let (row, _, _) = locking::workspace(&mut tx, id, false).await?;
            (row, None)
        };
        // A request timestamp cannot extend authority while it waits on a lock.
        let authority_now = if shared { now.max(clock_ms()) } else { now };
        let pilot_allowed = pilot_allowed
            && (!shared
                || self
                    .staging_candidate
                    .as_ref()
                    .is_some_and(|pin| pin.expires_at > authority_now));
        // A runtime between bootstrap and its first gateway commit is the
        // computer's only runtime, not a fenced one (see `lifecycle_enrolled`).
        if deleted(&row)
            || !lifecycle_enrolled(&row)
            || row["runtime_credential_hash"]
                .as_str()
                .is_none_or(|h| !equal(h, &hash(credential)))
            || row["request_config"]["runtimeCredentialExpiresAtMs"]
                .as_i64()
                .unwrap_or(0)
                <= authority_now
        {
            log_fence("lifecycle", id, &row, credential, authority_now);
            return Err(ApiError::unauthorized("workspace_runtime_fenced"));
        }
        if shared {
            tracing::debug!(
                target: "zuse_cloud::resume_timing",
                candidate_check_us = candidate_finished.duration_since(candidate_started).as_micros() as u64,
                transaction_begin_us = transaction_started.duration_since(candidate_finished).as_micros() as u64,
                workspace_lock_read_us = transaction_started.elapsed().as_micros() as u64,
                "memory_resume_authority_fence"
            );
        }
        if row["request_config"]["rustLifecycleOperation"].is_null() {
            if matches!(&request, RuntimeRequest::RecoveryRequired { .. }) {
                return Err(ApiError::conflict("cloud_memory_recovery_receipt_rejected"));
            }
            return Ok(json!({"directive":null}));
        }
        let op = match loaded_operation {
            Some(operation) => {
                validate_current(&row, &operation)?;
                operation
            }
            None => current(&mut tx, &row).await?,
        };
        let d = directive(&op)?;
        if let RuntimeRequest::RecoveryRequired { operation_id, code } = &request {
            let result = self
                .memory_recovery_report_tx(&mut tx, &row, &op, &d, operation_id, code, now)
                .await?;
            tx.commit().await?;
            let _ = self.mailbox_changes.send(Arc::from(id));
            return Ok(result);
        }
        if let Some(recovery) = memory_recovery_for(&row, &op) {
            if !matches!(&request, RuntimeRequest::Query) {
                return Err(ApiError::conflict("cloud_memory_recovery_receipt_rejected"));
            }
            tx.commit().await?;
            return Ok(json!({"directive":null,"recoveryRequired":recovery}));
        }
        if matches!(
            &request,
            RuntimeRequest::Query | RuntimeRequest::Resumed { .. }
        ) {
            if let Some(result) = self
                .memory_resume_authority_tx(&mut tx, &row, &op, &d, &early, pilot_allowed, now)
                .await?
            {
                tx.commit().await?;
                let _ = self.mailbox_changes.send(Arc::from(id));
                return Ok(result);
            }
        }
        let acknowledged = !matches!(&request, RuntimeRequest::Query);
        let completed_on_ack = matches!(&request, RuntimeRequest::Resumed { .. });
        match request {
            RuntimeRequest::RecoveryRequired { .. } => {
                unreachable!("handled before receipt mutation")
            }
            RuntimeRequest::Query => {}
            RuntimeRequest::Quiesced { operation_id } => {
                if operation_id != d.operation_id
                    || !matches!(d.action, Action::Pause | Action::Archive)
                    || !matches!(
                        d.phase.as_str(),
                        "quiescing" | "quiesced" | "pausing" | "paused"
                    )
                {
                    return Err(ApiError::conflict("cloud_lifecycle_receipt_rejected"));
                }
                if d.phase != "quiescing" {
                    return Ok(json!({"directive":d}));
                }
                phase(&mut tx, &row, &op, "quiesced", now).await?;
                sqlx::query("UPDATE api_cloud_workspaces SET runtime_state='offline',status_code='runtime-quiesced' WHERE workspace_id=$1").bind(id).execute(&mut *tx).await?;
            }
            RuntimeRequest::Parked { operation_id } => {
                let config = &row["request_config"];
                if config["rustRuntimeRepair"]["pauseOperationId"] == operation_id
                    && super::repair::leases_blocked(&row)
                {
                    return Err(ApiError::conflict(
                        "cloud_runtime_repair_full_shutdown_required",
                    ));
                }
                if operation_id != d.operation_id
                    || d.action != Action::Pause
                    || d.full_shutdown
                    || !matches!(
                        d.phase.as_str(),
                        "quiescing" | "quiesced" | "pausing" | "paused"
                    )
                    || config["rustMemorySleepVersion"] != 1
                    || !row["provider"]
                        .as_str()
                        .and_then(crate::providers::manifest::by_name)
                        .is_some_and(|m| m.memory_sleep)
                    || !config["rustStorageEnrollment"]["capabilities"]
                        .as_array()
                        .is_some_and(|c| {
                            c.iter()
                                .any(|v| v == zuse_protocol::cloud_lifecycle::MEMORY_CAPABILITY)
                        })
                {
                    return Err(ApiError::conflict("cloud_memory_park_receipt_rejected"));
                }
                let marker = json!({"version":1,"operationId":d.operation_id,"sourceMachineId":d.source_machine_id,"generation":d.generation,"storageIncarnationId":d.storage_incarnation_id});
                if d.phase != "quiescing" {
                    if config["rustMemoryParked"] != marker {
                        return Err(ApiError::conflict("cloud_memory_park_receipt_rejected"));
                    }
                    return Ok(json!({"directive":d}));
                }
                phase(&mut tx, &row, &op, "quiesced", now).await?;
                sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,'{rustMemoryParked}',$2),runtime_state='offline',status_code='runtime-memory-parked' WHERE workspace_id=$1")
                    .bind(id).bind(marker).execute(&mut *tx).await?;
            }
            RuntimeRequest::Resumed { operation_id, wake } => {
                if operation_id != d.operation_id
                    || d.action != Action::Resume
                    || !matches!(d.phase.as_str(), "waking" | "launching" | "ready")
                    || row["desired_state"] != "ready"
                {
                    return Err(ApiError::conflict("cloud_lifecycle_receipt_rejected"));
                }
                // This authenticated Ready receipt is stronger than a worker
                // observing it two seconds later. Complete ONLY its matching
                // durable job atomically, fencing any late worker delivery.
                // Record how the computer woke so the app can say whether it
                // kept memory; wake time runs from the resume operation's start.
                sqlx::query("WITH operation AS (UPDATE zuse_rust_lifecycle_operations SET phase='ready',updated_at=GREATEST(updated_at,$3),provider_effects=jsonb_set(provider_effects,'{timings}',jsonb_build_object('ready',$3::bigint)||COALESCE(provider_effects->'timings','{}'::jsonb)) WHERE operation_id=$2 AND workspace_id=$1 AND generation=$4 AND source_machine_id=$5 AND storage_incarnation_id=$6 RETURNING operation_id,created_at), workspace AS (UPDATE api_cloud_workspaces SET state='ready',runtime_state='online',status_code='ready',request_config=jsonb_set(jsonb_set(request_config-'rustMemoryParked'-'rustBackgroundWork','{rustLifecycleOperation}',$7),'{rustLastWake}',CASE WHEN request_config#>>'{rustLifecycleOperation,id}'=$2 AND request_config#>>'{rustLifecycleOperation,phase}'='ready' AND request_config ? 'rustLastWake' THEN request_config->'rustLastWake' ELSE jsonb_build_object('fromMemory',$10::jsonb,'at',$3::bigint,'ms',GREATEST(0,$3::bigint-(SELECT created_at FROM operation))) END),next_action_at=$8,revision=revision+1,updated_at=GREATEST(updated_at+1,$3) WHERE workspace_id=$1 AND EXISTS(SELECT 1 FROM operation) RETURNING workspace_id) UPDATE zuse_rust_jobs SET state='completed',lease_token=NULL,lease_expires_at=NULL,last_error_code=NULL,updated_at=GREATEST(updated_at,$3) WHERE resource_id=$1 AND resource_generation=$4 AND kind=$9 AND payload->>'operationId'=$2 AND state IN ('pending','running') AND EXISTS(SELECT 1 FROM workspace)")
                    .bind(id).bind(&d.operation_id).bind(now).bind(d.generation).bind(&d.source_machine_id).bind(&d.storage_incarnation_id).bind(json!({"id":d.operation_id,"action":d.action,"phase":"ready"})).bind(now+self.idle_ms).bind(JOB_KIND).bind(json!(wake.map(|w| w.from_memory))).execute(&mut *tx).await?;
            }
        }
        if acknowledged && !completed_on_ack {
            // Nonterminal ACKs never steal or extend a running lease. If its current delivery
            // races this ACK, lifecycle_save observes the changed phase.
            sqlx::query("UPDATE zuse_rust_jobs SET due_at=LEAST(due_at,$4) WHERE resource_id=$1 AND resource_generation=$2 AND kind=$3 AND payload->>'operationId'=$5 AND state='pending'")
                .bind(id).bind(d.generation).bind(JOB_KIND).bind(now).bind(&d.operation_id).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        if completed_on_ack {
            crate::events::hint::send();
        } else if acknowledged {
            wakeup::send();
        }
        Ok(json!({"directive":d}))
    }
    pub async fn lifecycle_once(
        &self,
        provider: &dyn RetainedProvider,
        now: i64,
    ) -> Result<bool, ApiError> {
        let Some(job) = jobs::claim(&self.pool, JOB_KIND, "workspace", now, 120_000).await? else {
            return Ok(false);
        };
        self.lifecycle_claimed(provider, &job, now).await?;
        Ok(true)
    }
    pub async fn lifecycle_registry_once(
        &self,
        registry: &crate::providers::registry::Registry,
        now: i64,
    ) -> Result<bool, ApiError> {
        let Some(job) = jobs::claim(&self.pool, JOB_KIND, "workspace", now, 120000).await? else {
            return Ok(false);
        };
        let adapter = self.provider_for_job(registry, &job).await?;
        self.lifecycle_claimed(&adapter, &job, now).await?;
        Ok(true)
    }
    pub(in crate::runtime) async fn lifecycle_claimed(
        &self,
        provider: &dyn RetainedProvider,
        job: &jobs::Job,
        now: i64,
    ) -> Result<(), ApiError> {
        let result = self.lifecycle_step(provider, job, now).await;
        self.keep_launch_rollback(job).await;
        self.lifecycle_settled(provider, job, result).await
    }
    /// A rollback made by this attempt's launch is recorded whatever the
    /// attempt's outcome (it usually succeeds on the previous runtime).
    pub(in crate::runtime) async fn keep_launch_rollback(&self, job: &jobs::Job) {
        if let Some(rollback) = super::launch_repair::take_rollback(&job.resource_id) {
            if let Err(error) = self
                .record_launch_rollback(&job.resource_id, &rollback, clock_ms())
                .await
            {
                tracing::warn!(workspace = %job.resource_id, code = error.code,
                    "Runtime rollback not recorded yet; kept for the next attempt");
                super::launch_repair::keep_rollback(&job.resource_id, rollback);
            }
        }
    }
    async fn lifecycle_settled(
        &self,
        provider: &dyn RetainedProvider,
        job: &jobs::Job,
        result: Result<(), ApiError>,
    ) -> Result<(), ApiError> {
        if let Err(error) = &result {
            // Diagnostics only: never let them change the failure handling.
            if let Err(stored) = super::launch_report::persist(&self.pool, &job.resource_id).await {
                tracing::debug!(%stored, "launch_report_not_stored");
            }
            // A computer its provider no longer has will not come back. Count
            // consecutive "missing" answers (claims and other outcomes don't
            // count) and stop after a few, leaving the workspace settled so
            // the user can recreate it instead of watching "Starting computer".
            let missing = if error.code == MACHINE_MISSING {
                sqlx::query_scalar::<_, i32>("UPDATE zuse_rust_jobs SET payload=jsonb_set(payload,'{missingObservations}',to_jsonb(COALESCE((payload->>'missingObservations')::int,0)+1)) WHERE job_id=$1 AND lease_token=$2 AND state='running' RETURNING (payload->>'missingObservations')::int")
                    .bind(&job.id).bind(&job.lease_token).fetch_optional(&self.pool).await?.unwrap_or(0)
            } else {
                self.clear_missing_observations(job).await?;
                0
            };
            if missing >= MISSING_CONFIRMATIONS {
                sqlx::query("UPDATE zuse_rust_jobs SET state='failed',last_error_code=$3,lease_token=NULL,lease_expires_at=NULL,updated_at=$4 WHERE job_id=$1 AND lease_token=$2 AND state='running'")
                    .bind(&job.id).bind(&job.lease_token).bind(error.code).bind(clock_ms()).execute(&self.pool).await?;
                self.settle_missing_machine(
                    &job.resource_id,
                    job.payload["operationId"].as_str(),
                    clock_ms(),
                )
                .await?;
                tracing::warn!(workspace = %job.resource_id, missing,
                    "Retained computer missing at its provider; lifecycle stopped");
                return result;
            }
            if self.settle_failed_resume(provider, job, error.code).await? {
                return result;
            }
            jobs::retry(&self.pool, &job, clock_ms(), error.code).await?;
            self.show_lifecycle_error(job, error.code).await?;
        } else if job.payload.get("missingObservations").is_some() {
            self.clear_missing_observations(job).await?;
        }
        result
    }
    /// The operation in progress shows its last error.
    pub(in crate::runtime) async fn show_lifecycle_error(
        &self,
        job: &jobs::Job,
        code: &str,
    ) -> Result<(), ApiError> {
        sqlx::query("UPDATE api_cloud_workspaces w SET status_code=$3,revision=revision+1,updated_at=GREATEST(updated_at+1,(extract(epoch from clock_timestamp())*1000)::bigint) WHERE workspace_id=$1 AND request_config->'rustLifecycleOperation'->>'id'=$2 AND desired_state<>'deleted' AND state NOT IN ('deleting','deleted') AND request_config->'rustLifecycleOperation'->>'phase' NOT IN ('paused','ready') AND request_config->'rustMemoryTransportRecovery'->>'operationId' IS DISTINCT FROM $2 AND EXISTS(SELECT 1 FROM zuse_rust_control_owners o WHERE o.resource_kind='workspace' AND o.resource_id=w.workspace_id AND o.backend='rust' AND o.generation=$4)").bind(&job.resource_id).bind(job.payload["operationId"].as_str()).bind(code).bind(job.generation).execute(&self.pool).await?;
        Ok(())
    }
    /// Its provider no longer has the machine: nothing is left to sleep.
    pub(in crate::runtime) async fn settle_missing_machine(
        &self,
        workspace: &str,
        operation: Option<&str>,
        now: i64,
    ) -> Result<(), ApiError> {
        sqlx::query("UPDATE api_cloud_workspaces SET state='paused',desired_state='paused',runtime_state='offline',status_code=$3,request_config=jsonb_set(request_config,'{rustLifecycleOperation,phase}','\"paused\"'),revision=revision+1,updated_at=GREATEST(updated_at+1,$4) WHERE workspace_id=$1 AND request_config->'rustLifecycleOperation'->>'id'=$2 AND desired_state<>'deleted' AND state NOT IN ('deleting','deleted')")
                    .bind(workspace).bind(operation).bind(MACHINE_MISSING).bind(now).execute(&self.pool).await?;
        Ok(())
    }
    /// A resume whose provider keeps refusing to start the computer (or that
    /// ran out of attempts) stops visibly instead of retrying for hours: the
    /// workspace settles to paused with the failure code, its saved messages
    /// stay queued, and Recreate becomes available (see
    /// `recreation::resume_failed`). Recreations own their wake failures.
    ///
    /// The provider machine is usually still running (it booted; only the
    /// runtime would not start), so settling never just rewrites the row: it
    /// hands the computer to a pause operation that puts the machine to sleep
    /// through the ordinary retained lifecycle (bounded retries, then the
    /// max-quiet-awake backstop, which watches `pausing`). That pause keeps
    /// the failure code as the status once it completes.
    async fn settle_failed_resume(
        &self,
        provider: &dyn RetainedProvider,
        job: &jobs::Job,
        code: &str,
    ) -> Result<bool, ApiError> {
        if !resume_failure_terminal(code) {
            return Ok(false);
        }
        let operation = job.payload["operationId"].as_str().unwrap_or("");
        let op: Option<(String, i64)> = sqlx::query_as("SELECT action,created_at FROM zuse_rust_lifecycle_operations WHERE operation_id=$1 AND workspace_id=$2 AND generation=$3")
            .bind(operation).bind(&job.resource_id).bind(job.generation).fetch_optional(&self.pool).await?;
        let Some((action, created_at)) = op else {
            return Ok(false);
        };
        let now = clock_ms();
        if !resume_overdue(&action, code, created_at, now) {
            return Ok(false);
        }
        let mut tx = self.pool.begin().await?;
        let (row, generation, _) = locking::workspace(&mut tx, &job.resource_id, true).await?;
        let config = &row["request_config"];
        if generation != job.generation
            || config["rustLifecycleOperation"]["id"] != operation
            || config["rustLifecycleOperation"]["action"] != "resume"
            || deleted(&row)
        {
            return Ok(false);
        }
        if recreation_owns_wake(config) {
            // A recreation's wake: the recreation owns the computer and its
            // attention state. Stop the wake at the same deadline (instead of
            // about 9.5 hours of retries); the recreation worker then turns
            // the failed wake into `attention-required`. The machine must
            // not keep running meanwhile: the wake is reset to its start (so
            // a recreation Retry wakes it again) and the machine is slept.
            let failed = sqlx::query("UPDATE zuse_rust_jobs SET state='failed',last_error_code=$3,lease_token=NULL,lease_expires_at=NULL,updated_at=$4 WHERE job_id=$1 AND lease_token=$2 AND state='running'")
                .bind(&job.id).bind(&job.lease_token).bind(code).bind(now).execute(&mut *tx).await?;
            if failed.rows_affected() != 1 {
                return Ok(false);
            }
            sqlx::query("UPDATE zuse_rust_lifecycle_operations SET phase='waking',provider_effects=provider_effects-'wake',updated_at=$2 WHERE operation_id=$1")
                .bind(operation).bind(now).execute(&mut *tx).await?;
            sqlx::query("UPDATE api_cloud_workspaces SET runtime_state='offline',request_config=jsonb_set(request_config,'{rustLifecycleOperation,phase}','\"waking\"'),revision=revision+1,updated_at=GREATEST(updated_at+1,$2) WHERE workspace_id=$1")
                .bind(&job.resource_id).bind(now).execute(&mut *tx).await?;
            tx.commit().await?;
            let machine = row["provider_sandbox_id"].as_str().unwrap_or("");
            let slept = machine.is_empty() || sleep_confirmed(provider, machine).await;
            if !slept {
                tracing::error!(workspace = %job.resource_id, machine,
                    "Could not sleep the machine of a failed recreation wake; it needs an operator");
            }
            tracing::warn!(workspace = %job.resource_id, operation, code, slept,
                "Cloud recreation wake could not start the computer; stopped for the recreation to report");
            return Ok(true);
        }
        // Workspace before job, the order every other lifecycle write uses.
        let failed = sqlx::query("UPDATE zuse_rust_jobs SET state='failed',last_error_code=$3,lease_token=NULL,lease_expires_at=NULL,updated_at=$4 WHERE job_id=$1 AND lease_token=$2 AND state='running'")
            .bind(&job.id).bind(&job.lease_token).bind(code).bind(now).execute(&mut *tx).await?;
        if failed.rows_affected() != 1 {
            return Ok(false);
        }
        let sleeping = settle_to_sleep(
            &mut tx,
            &row,
            generation,
            Some(operation),
            &format!("resume-failed:{operation}"),
            code,
            now,
        )
        .await?;
        tx.commit().await?;
        tracing::warn!(workspace = %job.resource_id, operation, code, sleeping,
            "Cloud resume could not start the computer; settled as paused and sleeping its machine");
        if sleeping {
            wakeup::send();
        }
        Ok(true)
    }
    /// Only consecutive "missing" answers count toward giving up.
    async fn clear_missing_observations(&self, job: &jobs::Job) -> Result<(), ApiError> {
        sqlx::query("UPDATE zuse_rust_jobs SET payload=payload-'missingObservations' WHERE job_id=$1 AND payload ? 'missingObservations'")
            .bind(&job.id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}
/// Settle a computer whose lifecycle operation will not finish: hand it to a
/// pause that puts its machine to sleep through the ordinary retained
/// lifecycle (bounded retries, then the max-quiet-awake backstop, which
/// watches `pausing`), keeping `code` as its status. With no machine or
/// retained disk to sleep, nothing keeps running and it is simply paused.
/// `failed_resume` records the resume being settled, so the failure stays
/// visible once the pause completes and Recreate is offered. Returns whether
/// a sleep was queued. The caller holds the workspace lock and commits.
pub(in crate::runtime) async fn settle_to_sleep(
    tx: &mut Transaction<'_, Postgres>,
    row: &Value,
    generation: i64,
    failed_resume: Option<&str>,
    command: &str,
    code: &str,
    now: i64,
) -> Result<bool, ApiError> {
    let id = required(row, "workspace_id")?;
    let mut config = row["request_config"].clone();
    let Some((machine, disk)) = settle_sleep(row) else {
        config["rustLifecycleOperation"]["phase"] = json!("paused");
        sqlx::query("UPDATE api_cloud_workspaces SET state='paused',desired_state='paused',runtime_state='offline',status_code=$3,request_config=$2,revision=revision+1,updated_at=GREATEST(updated_at+1,$4) WHERE workspace_id=$1")
            .bind(id).bind(&config).bind(code).bind(now).execute(&mut **tx).await?;
        return Ok(false);
    };
    let pause = uuid::Uuid::new_v4().to_string();
    progress(&mut config, &pause, Action::Pause, "quiesced");
    if let Some(operation) = failed_resume {
        config["rustResumeFailure"] = json!({
            "operationId": operation,
            "pauseOperationId": pause,
            "code": code,
            "at": now,
        });
    }
    // No runtime is up, so there is nothing to quiesce.
    sqlx::query("INSERT INTO zuse_rust_lifecycle_operations(operation_id,workspace_id,command_id,generation,source_machine_id,storage_incarnation_id,action,phase,created_at,updated_at) VALUES($1,$2,$3,$4,$5,$6,'pause','quiesced',$7,$7)")
        .bind(&pause).bind(id).bind(command).bind(generation)
        .bind(&machine).bind(&disk).bind(now).execute(&mut **tx).await?;
    sqlx::query("UPDATE api_cloud_workspaces SET state='pausing',desired_state='paused',runtime_state='offline',status_code=$3,request_config=$2,revision=revision+1,updated_at=GREATEST(updated_at+1,$4),next_action_at=$4 WHERE workspace_id=$1")
        .bind(id).bind(&config).bind(code).bind(now).execute(&mut **tx).await?;
    let sleep_job = jobs::enqueue(
        tx,
        &format!("lifecycle:{pause}"),
        JOB_KIND,
        id,
        generation,
        &json!({"operationId": pause}),
        now,
    )
    .await?;
    sqlx::query("UPDATE zuse_rust_jobs SET max_attempts=120 WHERE job_id=$1")
        .bind(sleep_job)
        .execute(&mut **tx)
        .await?;
    Ok(true)
}
/// Ask the provider to sleep `machine` and confirm it, a few bounded times.
async fn sleep_confirmed(provider: &dyn RetainedProvider, machine: &str) -> bool {
    for attempt in 0..SLEEP_ATTEMPTS {
        if attempt > 0 {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        }
        if let Err(error) = provider.pause_retained(machine).await {
            tracing::warn!(machine, attempt, ?error, "Machine sleep request failed");
            continue;
        }
        if let Ok(Some(found)) = provider.inspect_retained(machine).await
            && provider.completes_sleep(&found.state, false)
        {
            return true;
        }
    }
    false
}
const SLEEP_ATTEMPTS: u32 = 3;
/// An unfinished recreation owns the current wake.
fn recreation_owns_wake(config: &Value) -> bool {
    config["rustRecreation"]["operationId"].is_string()
        && !matches!(
            config["rustRecreation"]["phase"].as_str(),
            Some("ready" | "cancelled")
        )
}
/// The machine and retained disk a settled resume must still put to sleep.
fn settle_sleep(row: &Value) -> Option<(String, String)> {
    let machine = row["provider_sandbox_id"].as_str()?;
    let disk = row["request_config"]["rustRuntimeStorage"]["storageIncarnationId"].as_str()?;
    Some((machine.to_owned(), disk.to_owned()))
}
/// Status a completed pause leaves: the failure that settled a resume (its
/// pause keeps it visible), otherwise `paused`.
pub(crate) const PAUSED_STATUS_SQL: &str = "CASE WHEN request_config#>>'{rustResumeFailure,pauseOperationId}'=request_config#>>'{rustLifecycleOperation,id}' THEN COALESCE(request_config#>>'{rustResumeFailure,code}','paused') ELSE 'paused' END";
/// The provider no longer has the retained computer (in any cluster).
pub(crate) const MACHINE_MISSING: &str = "cloud_retained_machine_missing";
/// Consecutive "missing" observations before giving up.
const MISSING_CONFIRMATIONS: i32 = 3;
/// How long a resume may keep failing to start its computer before it stops
/// visibly; the same bound a first start has.
pub(crate) const RESUME_FAILURE_DEADLINE_MS: i64 = super::effects::ALLOCATION_START_DEADLINE_MS;
/// A retained launch failed and the automatic rollback and relaunch failed
/// too: the image cannot launch this computer's runtime. Retrying is futile.
use super::launch_repair::LAUNCH_INCOMPATIBLE;
/// Resume failures that settle the computer once overdue.
pub(crate) fn resume_failure_terminal(code: &str) -> bool {
    matches!(
        code,
        "cloud_retained_provider_failed" | "cloud_lifecycle_timed_out" | LAUNCH_INCOMPATIBLE
    )
}
/// A resume that ran out of attempts, or whose launch is permanently refused,
/// stops at once; one whose provider keeps failing stops after
/// [`RESUME_FAILURE_DEADLINE_MS`].
fn resume_overdue(action: &str, code: &str, created_at: i64, now: i64) -> bool {
    action == "resume"
        && resume_failure_terminal(code)
        && (matches!(code, "cloud_lifecycle_timed_out" | LAUNCH_INCOMPATIBLE)
            || now.saturating_sub(created_at) >= RESUME_FAILURE_DEADLINE_MS)
}
#[cfg(test)]
mod resume_failure_tests {
    use super::*;
    #[test]
    fn a_intern_computer_is_not_archived_like_a_chat() {
        let launched = json!({"request_config": {"computerPurpose": "zapper",
            "zapperLaunch": {"zapperId": "captain"}}, "idempotency_key": "zapper:captain"});
        let older = json!({"request_config": {}, "idempotency_key": "zapper:captain"});
        let chat = json!({"request_config": {}, "idempotency_key": "chat-1"});
        assert!(archive_refused(&launched) && archive_refused(&older));
        assert!(!archive_refused(&chat));
    }
    #[test]
    fn a_failing_resume_stops_at_its_deadline_and_a_timed_out_one_at_once() {
        let deadline = RESUME_FAILURE_DEADLINE_MS;
        let code = "cloud_retained_provider_failed";
        assert!(!resume_overdue("resume", code, 1_000, 1_000 + deadline - 1));
        assert!(resume_overdue("resume", code, 1_000, 1_000 + deadline));
        assert!(resume_overdue(
            "resume",
            "cloud_lifecycle_timed_out",
            1_000,
            1_001
        ));
        // Pauses, archives and unrelated errors keep their own handling.
        assert!(!resume_overdue("pause", code, 0, i64::MAX));
        assert!(!resume_overdue(
            "resume",
            "cloud_lifecycle_fenced",
            0,
            i64::MAX
        ));
        assert!(!resume_overdue("resume", MACHINE_MISSING, 0, i64::MAX));
        // Recreation wakes are stopped at the same deadline, not settled.
        assert!(recreation_owns_wake(
            &json!({"rustRecreation":{"operationId":"r","phase":"waking"}})
        ));
        assert!(!recreation_owns_wake(
            &json!({"rustRecreation":{"operationId":"r","phase":"ready"}})
        ));
        assert!(!recreation_owns_wake(&json!({})));
        // A launch the image permanently refuses settles at once.
        assert!(resume_overdue("resume", LAUNCH_INCOMPATIBLE, 1_000, 1_001));
        assert!(!resume_overdue("pause", LAUNCH_INCOMPATIBLE, 1_000, 1_001));
    }
}

pub(super) async fn require_resume_capacity(
    pin: Option<&crate::managed_bases::candidate::StagingBasePin>,
    tx: &mut Transaction<'_, Postgres>,
    row: &Value,
    now: i64,
) -> Result<(), ApiError> {
    if crate::managed_bases::candidate::compute_allowance(tx, pin, row, now).await? {
        return Ok(());
    }
    let account = required(row, "account_id")?;
    let entitled:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM api_entitlements WHERE account_id=$1 AND kind='cloud-workspace' AND (status IN ('active','grace') OR (status='ended' AND paid_through>$2)) AND (paid_through IS NULL OR paid_through>$2))").bind(account).bind(now).fetch_one(&mut **tx).await?;
    if !entitled {
        return Err(ApiError::forbidden("cloud_entitlement_required"));
    }
    if !(row["state"] == "ready" && row["desired_state"] == "ready") {
        crate::billing::require_hosted_execution_capacity(
            tx,
            account,
            Some(required(row, "workspace_id")?),
            now,
        )
        .await?;
    }
    crate::billing::require_capacity(tx, account, now).await?;
    crate::billing::require_creator_capacity(tx, row, now).await
}
fn clock_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
