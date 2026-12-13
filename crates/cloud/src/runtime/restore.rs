//! Verified archive replacement: fresh compute/credentials, unchanged logical storage and receipts.
use super::allocation::{AllocationProvider, RuntimeLaunch};
use super::recovery::{CapturePlan, RecoveryProvider, active_job, archive, defer, locked_op, save};
use super::*;
use crate::{
    jobs,
    providers::{MachineState, ProviderError},
};
use async_trait::async_trait;
use zeroize::Zeroizing;
use zuse_cloud_runtime::recovery::{RestoreEnrollment, RestoreReceipt};
use zuse_protocol::cloud::ArchivePhase;
mod admission;
mod initial_boot;
pub const MIGRATION: &str = include_str!("../../migrations/0007_restore.sql");
pub const JOB_KIND: &str = "workspace-restore";
fn fenced() -> ApiError {
    ApiError::conflict("cloud_archive_restore_fenced")
}
fn failed() -> ApiError {
    ApiError::unavailable("cloud_archive_restore_failed")
}
/// The restored machine was launched but no runtime enrolled in time.
pub const LAUNCH_TIMED_OUT: &str = "cloud_restore_launch_timed_out";
/// How long a restore may keep relaunching a runtime that never enrolls (a
/// launcher that exits 0 but whose runtime dies, say) before it stops
/// visibly instead of relaunching every two seconds forever. Counted from the
/// first launch; Resume after the failure starts it again.
pub const LAUNCH_DEADLINE_MS: i64 = 30 * 60 * 1000;
/// The first launch is overdue and no runtime is serving.
fn launch_overdue(payload: &Value, row: &Value, now: i64) -> bool {
    payload["launchStartedAt"]
        .as_i64()
        .is_some_and(|first| now.saturating_sub(first) >= LAUNCH_DEADLINE_MS)
        && !(row["runtime_state"] == "online" && storage_enrolled(row))
}
fn context(workspace: &str, operation: &str, generation: i64) -> String {
    format!("rust-workspace-restore-boot:{workspace}:{generation}:{operation}")
}
/// Internal seam: the only production adapter is
/// [`crate::runtime::provider::RuntimeProvider`], which translates these calls
/// onto [`crate::providers::contract::Provider`]. Public only so the crate's
/// integration tests can fake it.
#[async_trait]
pub trait RestoreProvider: AllocationProvider + RecoveryProvider {
    async fn prepare_recreation(
        &self,
        _machine: &str,
        _request: &Value,
    ) -> Result<Value, ProviderError> {
        Err(ProviderError::Rejected)
    }
    async fn restore(&self, machine: &str, plan: &CapturePlan) -> Result<(), ProviderError>;
    async fn installed(&self, machine: &str, archive: &str) -> Result<bool, ProviderError>;
}
impl RuntimeControl {
    /// Caller holds owner FOR UPDATE before the workspace row; ownership changes atomically with intent.
    pub(super) async fn queue_restore_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        command: &str,
        now: i64,
    ) -> Result<(), ApiError> {
        let op = locked_op(tx, row).await?;
        let mut a = archive(row)?;
        if op["phase"] != "retired"
            || !a.backup_verified()
            || !row["provider_sandbox_id"].is_null()
            || lifecycle::deleted(row)
        {
            return Err(fenced());
        }
        crate::images::deletion::snapshot_read_guard(tx, required(row, "account_id")?, None)
            .await?;
        lifecycle::require_resume_capacity(self.staging_candidate.as_deref(), tx, row, now).await?;
        let ready: bool = crate::db::schema::present_in(
            &mut **tx,
            "SELECT to_regclass('zuse_rust_restores') IS NOT NULL",
        )
        .await?;
        if !ready {
            return Err(ApiError::unavailable("cloud_restore_schema_not_ready"));
        }
        let snapshot = if let Some(release) = row["managed_release_id"].as_str() {
            if row["request_config"]["managedReleaseId"] != release {
                return Err(fenced());
            }
            if !row["request_config"]["managedCandidateSha256"].is_null() {
                let pin = self
                    .staging_candidate
                    .as_ref()
                    .filter(|p| {
                        p.applies(
                            required(row, "account_id").unwrap_or(""),
                            required(row, "provider").unwrap_or(""),
                        )
                    })
                    .ok_or_else(|| {
                        ApiError::forbidden("staging_managed_base_candidate_not_selected")
                    })?;
                // The current pin or its retained binding for this computer;
                // the same exact candidate the resume admission above checked.
                let pin = pin.pin_for_row(row).map_err(|error| match error.code {
                    "staging_managed_base_candidate_fenced" => fenced(),
                    _ => error,
                })?;
                if pin.release_id != release {
                    return Err(fenced());
                }
                pin.load(tx, now, true).await?.artifact_id
            } else {
                crate::managed_bases::retained_source(tx, required(row, "provider")?, release)
                    .await?
            }
        } else {
            // Reuse an approved native image from this account and project, never an arbitrary snapshot ID.
            let snapshot:Option<String>=sqlx::query_scalar("SELECT b.snapshot_id FROM api_cloud_project_builds b WHERE b.account_id=$1 AND (b.project_id=$2 OR b.settings->'rustRuntimeRepositoryLayouts' ? $2) AND b.provider=$3 AND b.state='ready' AND b.settings->>'runtimeRpcProtocol'='zuse-rpc-v1' AND b.settings->>'rustRuntimeStorageFormat'='zuse-rust-engine-v1' AND NOT EXISTS(SELECT 1 FROM api_cloud_snapshots s WHERE (s.provider=b.provider OR (b.provider='boxd' AND s.provider='box')) AND s.snapshot_id=b.snapshot_id AND s.state IN ('deleting','deleted')) ORDER BY b.updated_at DESC LIMIT 1 FOR SHARE").bind(required(row,"account_id")?).bind(required(row,"project_id")?).bind(required(row,"provider")?).fetch_optional(&mut **tx).await?;
            snapshot.ok_or_else(|| ApiError::conflict("cloud_restore_image_required"))?
        };
        // Same release, but the account's user image on it when one is ready:
        // unarchive and "Update computer" keep the setup script's tools.
        let user_image = match row["managed_release_id"].as_str() {
            Some(release) if row["request_config"]["managedCandidateSha256"].is_null() => {
                crate::project_caches::user_images::selection::for_restore_tx(
                    tx,
                    required(row, "account_id")?,
                    required(row, "provider")?,
                    release,
                )
                .await?
                .filter(|hit| hit.base_artifact_id == snapshot)
            }
            _ => None,
        };
        let snapshot = user_image
            .as_ref()
            .map(|hit| hit.artifact_id.clone())
            .unwrap_or(snapshot);
        let previous = row["request_config"]["runtimeGeneration"]
            .as_i64()
            .ok_or_else(fenced)?;
        let generation = previous.checked_add(1).ok_or_else(fenced)?;
        let epoch = row["request_config"]["gatewayEpoch"]
            .as_i64()
            .unwrap_or(previous)
            .checked_add(1)
            .ok_or_else(fenced)?;
        let operation = uuid::Uuid::new_v4().to_string();
        let name = format!(
            "zr-{}",
            &hash(&format!(
                "restore:{}:{operation}",
                required(row, "workspace_id")?
            ))[..55]
        );
        let boot = Zeroizing::new(format!(
            "rust_boot_{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        ));
        let sealed = self
            .master
            .seal_api(
                &context(required(row, "workspace_id")?, &operation, generation),
                &boot,
            )
            .map_err(|_| failed())?;
        sqlx::query("INSERT INTO zuse_rust_restores(operation_id,archive_operation_id,workspace_id,generation,command_id,snapshot_id,machine_name,sealed_boot_token,boot_expires_at,phase,created_at,updated_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,'planned',$10,$10)").bind(&operation).bind(&a.id).bind(required(row,"workspace_id")?).bind(generation).bind(command).bind(snapshot).bind(name).bind(sealed).bind(now+1800000).bind(now).execute(&mut **tx).await?;
        sqlx::query("UPDATE zuse_rust_control_owners SET generation=$2,updated_at=$3 WHERE resource_kind='workspace' AND resource_id=$1 AND backend='rust' AND generation=$4").bind(required(row,"workspace_id")?).bind(generation).bind(now).bind(previous).execute(&mut **tx).await?;
        sqlx::query("UPDATE zuse_rust_recovery_operations SET phase='restoring',restore_generation=$2,updated_at=$3 WHERE operation_id=$1").bind(&a.id).bind(generation).bind(now).execute(&mut **tx).await?;
        a.phase = ArchivePhase::Restoring;
        a.expires_at_ms = now + 3600000;
        let mut config = row["request_config"].clone();
        for key in [
            "runtimeBootstrapReceipt",
            "initialRuntimeBootstrapReceipt",
            "runtimeCredentialRenewal",
            "runtimeCredentialKeyThumbprint",
            "runtimeSigningKeyThumbprint",
            "rustStorageEnrollment",
            "rustRecoveryRestore",
            "rustRestoreRequested",
        ] {
            config.as_object_mut().ok_or_else(fenced)?.remove(key);
        }
        super::runtime_updates::fresh_machine(&mut config);
        // Never advertise the retired machine's CLI while the replacement
        // boots. Explicit recreation must also give it a fresh retry budget.
        // The actual session files and bundle store live in the archive.
        let workspace = required(row, "workspace_id")?;
        clear_restored_cli_bindings(tx, workspace).await?;
        if super::recreation::target_release(row).is_some() {
            for table in [
                "zuse_rust_runtime_update_failures",
                "zuse_rust_harness_update_failures",
            ] {
                if sqlx::query_scalar::<_, bool>("SELECT to_regclass($1) IS NOT NULL")
                    .bind(table)
                    .fetch_one(&mut **tx)
                    .await?
                {
                    sqlx::query(&format!("DELETE FROM {table} WHERE workspace_id=$1"))
                        .bind(workspace)
                        .execute(&mut **tx)
                        .await?;
                }
            }
        }
        config
            .as_object_mut()
            .ok_or_else(fenced)?
            .remove("rustMachineImage");
        if let Some(hit) = &user_image {
            config["rustMachineImage"] = hit.config();
        }
        config["runtimeGeneration"] = json!(generation);
        config["gatewayEpoch"] = json!(epoch);
        config["recoveryArchive"] = serde_json::to_value(a).map_err(|_| failed())?;
        config["rustRestoreOperationId"] = json!(operation);
        config["startupTimings"] = json!({"requestedAt":now,"resumeRequestedAt":now});
        sqlx::query("UPDATE api_cloud_workspaces SET state='provisioning',desired_state='ready',runtime_state='offline',status_code='archive-restore-queued',runtime_credential_hash=NULL,runtime_boot_token_hash=NULL,runtime_boot_token_expires_at=NULL,request_config=$2,revision=revision+1,updated_at=GREATEST(updated_at+1,$3) WHERE workspace_id=$1").bind(required(row,"workspace_id")?).bind(config).bind(now).execute(&mut **tx).await?;
        sqlx::query("DELETE FROM zuse_rust_gateway_leases WHERE workspace_id=$1")
            .bind(required(row, "workspace_id")?)
            .execute(&mut **tx)
            .await?;
        jobs::enqueue(
            tx,
            &format!("restore:{operation}"),
            JOB_KIND,
            required(row, "workspace_id")?,
            generation,
            &json!({"operationId":operation}),
            now,
        )
        .await?;
        Ok(())
    }
    pub(super) async fn validate_restore_enrollment(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        generation: i64,
    ) -> Result<(), ApiError> {
        let op = locked_op(tx, row).await?;
        let restore:Option<Value>=sqlx::query_scalar("SELECT to_jsonb(r) FROM zuse_rust_restores r WHERE operation_id=$1 AND workspace_id=$2 AND generation=$3").bind(row["request_config"]["rustRestoreOperationId"].as_str()).bind(required(row,"workspace_id")?).bind(generation).fetch_optional(&mut **tx).await?;
        let restore = restore.ok_or_else(fenced)?;
        let grant: RestoreEnrollment =
            serde_json::from_value(row["request_config"]["rustRecoveryRestore"].clone())
                .map_err(|_| fenced())?;
        if !matches!(
            restore["phase"].as_str(),
            Some("restored" | "launching" | "ready")
        ) || restore["machine_id"] != row["provider_sandbox_id"]
            || grant.generation != generation
            || grant.machine_id != required(row, "provider_sandbox_id")?
            || serde_json::to_value(&grant.receipt.binding).map_err(|_| failed())? != op["binding"]
            || grant.receipt.archive_sha256 != required(&op, "verified_archive_sha256")?
        {
            return Err(fenced());
        }
        Ok(())
    }
    pub async fn restore_once(
        &self,
        provider: &dyn RestoreProvider,
        now: i64,
    ) -> Result<bool, ApiError> {
        let ready: bool = crate::db::schema::present(
            &self.pool,
            "SELECT to_regclass('zuse_rust_restores') IS NOT NULL",
        )
        .await?;
        if !ready {
            return Ok(false);
        }
        let Some(job) = jobs::claim(&self.pool, JOB_KIND, "workspace", now, 120000).await? else {
            return Ok(false);
        };
        self.restore_run_job(provider, &job, now).await
    }
    pub(super) async fn restore_run_job(
        &self,
        provider: &dyn RestoreProvider,
        job: &jobs::Job,
        now: i64,
    ) -> Result<bool, ApiError> {
        let result = self.restore_step(provider, job, now).await;
        if let Err(error) = &result {
            if let Err(stored) = super::launch_report::persist(&self.pool, &job.resource_id).await {
                tracing::debug!(%stored, "launch_report_not_stored");
            }
            // A late provider response cannot overwrite a newer generation's status.
            let at = chrono::Utc::now().timestamp_millis();
            sqlx::query("UPDATE api_cloud_workspaces w SET status_code=$3,revision=revision+1 WHERE workspace_id=$1 AND request_config->>'rustRestoreOperationId'=$2 AND state='provisioning' AND desired_state='ready' AND EXISTS(SELECT 1 FROM zuse_rust_jobs j JOIN zuse_rust_control_owners o ON o.resource_kind='workspace' AND o.resource_id=j.resource_id AND o.backend='rust' AND o.generation=j.resource_generation WHERE j.job_id=$4 AND j.lease_token=$5 AND j.state='running' AND j.lease_expires_at>$6 AND j.resource_generation=$7)")
                .bind(&job.resource_id).bind(job.payload["operationId"].as_str()).bind(error.code).bind(&job.id).bind(&job.lease_token).bind(at).bind(job.generation).execute(&self.pool).await?;
            if error.code == LAUNCH_TIMED_OUT {
                // Permanent until Resume: never retried on its own.
                sqlx::query("UPDATE zuse_rust_jobs SET state='failed',last_error_code=$3,lease_token=NULL,lease_expires_at=NULL,updated_at=$4 WHERE job_id=$1 AND lease_token=$2 AND state='running'")
                    .bind(&job.id).bind(&job.lease_token).bind(error.code).bind(at).execute(&self.pool).await?;
                tracing::warn!(workspace = %job.resource_id, operation = job.payload["operationId"].as_str().unwrap_or(""),
                    "Cloud restore launched its machine but no runtime enrolled before the deadline; stopped");
            } else {
                jobs::retry(&self.pool, job, at, error.code).await?;
            }
        }
        result.map(|_| true)
    }
    async fn restore_step(
        &self,
        provider: &dyn RestoreProvider,
        job: &jobs::Job,
        now: i64,
    ) -> Result<(), ApiError> {
        let _effects = effects::Guard::acquire(&job.resource_id)?;
        self.worker_job_scope_access(job, "restore", now).await?;
        let (mut tx, mut row, _, mut a, mut restore) = self.restore_locked(job).await?;
        let mut op;
        let generation = job.generation;
        if row["provider"] != AllocationProvider::provider_id(provider)
            || row["provider"] != RecoveryProvider::provider_id(provider)
        {
            return Err(ApiError::conflict("cloud_provider_identity_mismatch"));
        }
        let operation = required(&restore, "operation_id")?.to_owned();
        if row["runtime_state"] == "online"
            && storage_enrolled(&row)
            && row["request_config"]["rustLifecycleOperation"]["id"] == operation
            && row["request_config"]["rustLifecycleOperation"]["phase"] == "ready"
        {
            a.phase = ArchivePhase::Restored;
            sqlx::query("UPDATE zuse_rust_recovery_operations SET phase='restored',updated_at=$2 WHERE operation_id=$1").bind(&a.id).bind(now).execute(&mut *tx).await?;
            sqlx::query("UPDATE zuse_rust_restores SET phase='ready',sealed_boot_token=NULL,updated_at=$2 WHERE operation_id=$1").bind(&operation).bind(now).execute(&mut *tx).await?;
            save(&mut tx, &row, &a, "ready", now).await?;
            defer(&mut tx, job, true, now).await?;
            tx.commit().await?;
            return Ok(());
        }
        lifecycle::require_resume_capacity(self.staging_candidate.as_deref(), &mut tx, &row, now)
            .await?;
        let name = required(&restore, "machine_name")?.to_owned();
        if restore["machine_id"].is_null() {
            tx.commit().await?;
            let known =
                effects::created_identity(&self.pool, &job.resource_id, &operation, &name).await?;
            let found = if let Some(id) = known.as_deref() {
                AllocationProvider::inspect_id(provider, id).await
            } else {
                AllocationProvider::find(provider, &name).await
            }
            .map_err(|_| failed())?;
            let machine = match found {
                Some(machine) => machine,
                None => {
                    if known.is_some() {
                        return Err(ApiError::conflict("cloud_restore_target_missing"));
                    }
                    let (admission, _, _, _, current) = self.restore_locked(job).await?;
                    if !current["machine_id"].is_null() {
                        return Err(fenced());
                    }
                    admission.commit().await?;
                    effects::creating(&self.pool, &job.resource_id, &operation, &name).await?;
                    let result = AllocationProvider::create_operation(
                        provider,
                        required(&restore, "snapshot_id")?,
                        &name,
                        &operation,
                    )
                    .await;
                    effects::created(&self.pool, &operation, &result).await?;
                    result.map_err(|_| failed())?
                }
            };
            effects::created(&self.pool, &operation, &Ok(machine.clone())).await?;
            (tx, row, op, a, restore) = self.restore_locked(job).await?;
            if !restore["machine_id"].is_null() {
                return Err(fenced());
            }
            if machine.name != name || machine.id.is_empty() || machine.id == a.source_sandbox_id {
                return Err(fenced());
            }
            sqlx::query("UPDATE zuse_rust_restores SET machine_id=$2,phase='allocated',updated_at=$3 WHERE operation_id=$1").bind(&operation).bind(&machine.id).bind(now).execute(&mut *tx).await?;
            sqlx::query("UPDATE api_cloud_workspaces SET provider_sandbox_id=$2,status_code='archive-restoring',revision=revision+1 WHERE workspace_id=$1 AND provider_sandbox_id IS NULL").bind(&job.resource_id).bind(&machine.id).execute(&mut *tx).await?;
            sqlx::query("INSERT INTO zuse_rust_lifecycle_operations(operation_id,workspace_id,command_id,generation,source_machine_id,storage_incarnation_id,action,phase,created_at,updated_at) VALUES($1,$2,$3,$4,$5,$6,'resume','waking',$7,$7)").bind(&operation).bind(&job.resource_id).bind(required(&restore,"command_id")?).bind(generation).bind(&machine.id).bind(required(&op,"storage_incarnation_id")?).bind(now).execute(&mut *tx).await?;
            let mut config = row["request_config"].clone();
            config["rustLifecycleOperation"] =
                json!({"id":operation,"action":"resume","phase":"waking"});
            sqlx::query("UPDATE api_cloud_workspaces SET request_config=$2 WHERE workspace_id=$1")
                .bind(&job.resource_id)
                .bind(config)
                .execute(&mut *tx)
                .await?;
        } else {
            let id = required(&restore, "machine_id")?.to_owned();
            if row["provider_sandbox_id"] != id || id == a.source_sandbox_id {
                return Err(fenced());
            }
            tx.commit().await?;
            let machine = AllocationProvider::inspect_id(provider, &id)
                .await
                .map_err(|_| failed())?
                .ok_or_else(|| ApiError::conflict("cloud_restore_target_missing"))?;
            let runtime_ready = if machine.state == MachineState::Running {
                AllocationProvider::runtime_ready(provider, &id)
                    .await
                    .map_err(|_| failed())?
            } else {
                false
            };
            (tx, row, op, a, restore) = self.restore_locked(job).await?;
            if restore["machine_id"] != id {
                return Err(fenced());
            }
            if machine.id != id || machine.name != name {
                return Err(fenced());
            }
            // A launched machine that stops answering readiness is still
            // bound by the launch deadline.
            if launch_overdue(&job.payload, &row, now) {
                return Err(ApiError::unavailable(LAUNCH_TIMED_OUT));
            }
            if machine.state == MachineState::Running && !runtime_ready {
                defer(&mut tx, job, false, now).await?;
                tx.commit().await?;
                return Ok(());
            }
            recovery::observe_runtime(
                &mut tx,
                &row,
                &id,
                restore["running_since"].as_i64().unwrap_or(now),
                Some(&machine),
                now,
            )
            .await?;
            if machine.state == MachineState::Running {
                sqlx::query("UPDATE zuse_rust_restores SET running_since=COALESCE(running_since,$2) WHERE operation_id=$1").bind(&operation).bind(now).execute(&mut *tx).await?;
            }
            if !restore["provider_effects"]["wake"].is_null() {
                tx.commit().await?;
                let completed = self.restore_wake(provider, job, &machine).await?;
                (tx, row, op, a, restore) = self.restore_locked(job).await?;
                if !completed {
                    defer(&mut tx, job, false, now).await?;
                    tx.commit().await?;
                    return Ok(());
                }
            }
            if machine.state != MachineState::Running {
                tx.commit().await?;
                self.restore_wake(provider, job, &machine).await?;
                (tx, _, _, _, _) = self.restore_locked(job).await?;
            } else if matches!(restore["phase"].as_str(), Some("allocated" | "restoring")) {
                if !row["request_config"]["initialRuntimeBootstrap"].is_null() {
                    tx.commit().await?;
                    if !self.initial_restore_boot(provider, job).await? {
                        (tx, _, _, _, _) = self.restore_locked(job).await?;
                        defer(&mut tx, job, false, now).await?;
                        tx.commit().await?;
                        return Ok(());
                    }
                    (tx, row, op, a, restore) = self.restore_locked(job).await?;
                }
                tx.commit().await?;
                let installed = provider.installed(&id, &a.id).await.map_err(|_| failed())?;
                (tx, row, op, a, _) = self.restore_locked(job).await?;
                if installed {
                    tx.commit().await?;
                    RecoveryProvider::stop_capture(provider, &id, &a.id)
                        .await
                        .map_err(|_| failed())?;
                    self.recreation_prepare_environment(
                        provider,
                        job,
                        &id,
                        chrono::Utc::now().timestamp_millis(),
                    )
                    .await?;
                    (tx, row, op, _, restore) = self.restore_locked(job).await?;
                    let grant = RestoreEnrollment {
                        receipt: RestoreReceipt {
                            binding: serde_json::from_value(op["binding"].clone())
                                .map_err(|_| fenced())?,
                            archive_sha256: required(&op, "verified_archive_sha256")?.into(),
                        },
                        generation,
                        machine_id: id.clone(),
                    };
                    let boot = self.restore_boot(&job.resource_id, &restore)?;
                    let mut config = row["request_config"].clone();
                    config["rustRecoveryRestore"] =
                        serde_json::to_value(grant).map_err(|_| failed())?;
                    sqlx::query("UPDATE api_cloud_workspaces SET runtime_boot_token_hash=$2,runtime_boot_token_expires_at=$3,request_config=$4,status_code='archive-restore-enrolling',revision=revision+1 WHERE workspace_id=$1").bind(&job.resource_id).bind(hash(&boot)).bind(now+1800000).bind(config).execute(&mut *tx).await?;
                    sqlx::query("UPDATE zuse_rust_restores SET phase='restored',boot_expires_at=$2+1800000,updated_at=$2 WHERE operation_id=$1").bind(&operation).bind(now).execute(&mut *tx).await?;
                } else {
                    if a.expires_at_ms <= now {
                        a.expires_at_ms = now + 3600000;
                        save(&mut tx, &row, &a, "archive-restoring", now).await?;
                    }
                    let plan = self.capture_plan(&row, &a, op["binding"].clone())?;
                    let mut config: Value =
                        serde_json::from_str(&plan.config).map_err(|_| failed())?;
                    config["mode"] = json!("restore");
                    let plan = CapturePlan {
                        config: Zeroizing::new(config.to_string()),
                        ..plan
                    };
                    sqlx::query("UPDATE zuse_rust_restores SET phase='restoring',updated_at=$2 WHERE operation_id=$1").bind(&operation).bind(now).execute(&mut *tx).await?;
                    tx.commit().await?;
                    provider.restore(&id, &plan).await.map_err(|_| failed())?;
                    (tx, _, _, _, _) = self.restore_locked(job).await?;
                }
            } else if matches!(restore["phase"].as_str(), Some("restored" | "launching")) {
                // Provider inspection releases our row lock. The enrolled guest may
                // have acknowledged resume in that interval; never rewind its ready
                // phase or relaunch an online runtime from a stale worker snapshot.
                if row["runtime_state"] == "online" && storage_enrolled(&row) {
                    defer(&mut tx, job, false, now).await?;
                    tx.commit().await?;
                    return Ok(());
                }
                if launch_overdue(&job.payload, &row, now) {
                    return Err(ApiError::unavailable(LAUNCH_TIMED_OUT));
                }
                if restore["boot_expires_at"].as_i64().unwrap_or(0) <= now {
                    if !row["request_config"]["runtimeBootstrapReceipt"].is_null() {
                        return Err(ApiError::conflict("cloud_restore_boot_expired"));
                    }
                    // No runtime has enrolled: renew only this operation's unpublished bootstrap grant.
                    let boot = self.restore_boot(&job.resource_id, &restore)?;
                    sqlx::query("UPDATE zuse_rust_restores SET boot_expires_at=$2,updated_at=$3 WHERE operation_id=$1").bind(&operation).bind(now+1800000).bind(now).execute(&mut *tx).await?;
                    sqlx::query("UPDATE api_cloud_workspaces SET runtime_boot_token_hash=$2,runtime_boot_token_expires_at=$3 WHERE workspace_id=$1").bind(&job.resource_id).bind(hash(&boot)).bind(now+1800000).execute(&mut *tx).await?;
                    defer(&mut tx, job, false, now).await?;
                    tx.commit().await?;
                    return Ok(());
                }
                self.validate_restore_enrollment(&mut tx, &row, generation)
                    .await?;
                let launch = RuntimeLaunch {
                    operation_id: operation.clone(),
                    workspace_id: job.resource_id.clone(),
                    generation,
                    incarnation: required(&op, "storage_incarnation_id")?.into(),
                    api_url: self.signer.issuer(),
                    boot_token: self.restore_boot(&job.resource_id, &restore)?,
                };
                // Authorization is committed before the guest's HTTP bootstrap can acquire this row.
                sqlx::query("UPDATE zuse_rust_restores SET phase='launching',updated_at=$2 WHERE operation_id=$1").bind(&operation).bind(now).execute(&mut *tx).await?;
                // The launch deadline counts from the first launch.
                sqlx::query("UPDATE zuse_rust_jobs SET payload=payload||jsonb_build_object('launchStartedAt',$3::bigint) WHERE job_id=$1 AND lease_token=$2 AND NOT payload ? 'launchStartedAt'")
                    .bind(&job.id).bind(&job.lease_token).bind(now).execute(&mut *tx).await?;
                sqlx::query("UPDATE zuse_rust_lifecycle_operations SET phase='launching',updated_at=$2 WHERE operation_id=$1").bind(&operation).bind(now).execute(&mut *tx).await?;
                let mut config = row["request_config"].clone();
                config["rustLifecycleOperation"]["phase"] = json!("launching");
                sqlx::query(
                    "UPDATE api_cloud_workspaces SET request_config=$2 WHERE workspace_id=$1",
                )
                .bind(&job.resource_id)
                .bind(config)
                .execute(&mut *tx)
                .await?;
                tx.commit().await?;
                AllocationProvider::launch(provider, &id, &launch)
                    .await
                    .map_err(|_| failed())?;
                let (mut tx, _, _, _, _) = self.restore_locked(job).await?;
                defer(&mut tx, job, false, now).await?;
                tx.commit().await?;
                return Ok(());
            } else {
                return Err(fenced());
            }
        }
        defer(&mut tx, job, false, now).await?;
        tx.commit().await?;
        Ok(())
    }
    fn restore_boot(
        &self,
        workspace: &str,
        restore: &Value,
    ) -> Result<Zeroizing<String>, ApiError> {
        let bytes = self
            .master
            .open_api(
                &context(
                    workspace,
                    required(restore, "operation_id")?,
                    restore["generation"].as_i64().ok_or_else(fenced)?,
                ),
                required(restore, "sealed_boot_token")?,
            )
            .map_err(|_| failed())?;
        Ok(Zeroizing::new(
            String::from_utf8(bytes.to_vec()).map_err(|_| failed())?,
        ))
    }
}

// Older servers/guests and in-progress schema rollouts have no CLI registry.
// A restore must still work; absence already means that CLI support is unknown.
async fn clear_restored_cli_bindings(
    tx: &mut Transaction<'_, Postgres>,
    workspace: &str,
) -> Result<(), ApiError> {
    let available: bool =
        sqlx::query_scalar("SELECT to_regclass('zuse_rust_harness_bindings') IS NOT NULL")
            .fetch_one(&mut **tx)
            .await?;
    if available {
        sqlx::query("DELETE FROM zuse_rust_harness_bindings WHERE workspace_id=$1")
            .bind(workspace)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

#[cfg(test)]
mod cli_binding_tests {
    use super::*;
    #[tokio::test]
    #[ignore = "requires isolated localhost PostgreSQL"]
    async fn restore_clears_only_its_bindings_and_accepts_a_legacy_schema() {
        let pool = PgPool::connect(&std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        let mut tx = pool.begin().await.unwrap();
        sqlx::query("SET LOCAL search_path=pg_temp")
            .execute(&mut *tx)
            .await
            .unwrap();
        clear_restored_cli_bindings(&mut tx, "restored")
            .await
            .unwrap();
        sqlx::raw_sql("CREATE TEMP TABLE zuse_rust_harness_bindings(workspace_id text); INSERT INTO zuse_rust_harness_bindings VALUES('restored'),('other');").execute(&mut *tx).await.unwrap();
        clear_restored_cli_bindings(&mut tx, "restored")
            .await
            .unwrap();
        let remaining: Vec<String> =
            sqlx::query_scalar("SELECT workspace_id FROM zuse_rust_harness_bindings")
                .fetch_all(&mut *tx)
                .await
                .unwrap();
        assert_eq!(remaining, vec!["other"]);
        tx.rollback().await.unwrap();
        pool.close().await;
    }
}
