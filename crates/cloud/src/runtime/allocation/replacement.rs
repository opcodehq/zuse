//! A new computer that never answers is replaced by another one.
//!
//! The provider sometimes hands out a computer that runs but stops answering
//! (no command, no upload) before its runtime connected. Asking it again cannot
//! help, and the chat's first message waited behind it until the start deadline
//! stopped the start. Nothing of the person is on such a computer: its disk is
//! the image it was made from. So it is removed and the same start goes on with
//! a new computer.
//!
//! The order keeps every crash safe:
//!   1. one transaction records the replacement and renews the boot grant, so
//!      the old computer can no longer connect;
//!   2. the provider removes the old computer, and confirms it is gone;
//!   3. one transaction forgets it and gives the start a new computer name, so
//!      the ordinary create path makes the next computer.
//!
//! A worker that dies in between finds the record and goes on from there. One
//! start replaces its computer once; a Retry by a person is a new start.
use super::*;

/// How long a new computer may take to connect its runtime. The slowest of 258
/// that connected needed 30 seconds (production and staging, 2026-12-27).
pub(crate) const REPLACE_AFTER_MS: i64 = 90_000;
const MARKER: &str = "rustAllocationReplacement";

/// The start this row is in: the one the first request began (0), or the one a
/// person's latest Retry began.
fn start(row: &Value, operation: &Value) -> i64 {
    let retry = &row["request_config"]["rustAllocationStartRetry"];
    (retry["operationId"] == operation["operation_id"])
        .then(|| retry["approvedAt"].as_i64())
        .flatten()
        .unwrap_or(0)
}
fn removing(row: &Value, operation: &Value, machine: &str) -> bool {
    let marker = &row["request_config"][MARKER];
    marker["state"] == "removing"
        && marker["operationId"] == operation["operation_id"]
        && marker["machineId"] == machine
}
/// The computer has had its time, nothing ever connected from it, and this
/// start has not replaced one yet.
fn due(row: &Value, operation: &Value, machine: &str, now: i64) -> bool {
    let config = &row["request_config"];
    let marker = &config[MARKER];
    let replaced = marker["operationId"] == operation["operation_id"]
        && marker["start"] == start(row, operation);
    !replaced
        && matches!(operation["phase"].as_str(), Some("allocated" | "launching"))
        && operation["machine_id"] == machine
        && row["provider_sandbox_id"] == machine
        && row["state"] == "provisioning"
        && row["runtime_state"] != "online"
        && row["runtime_credential_hash"].is_null()
        && config["rustStorageEnrollment"].is_null()
        && config["runtimeBootstrapReceipt"].is_null()
        && config["startupTimings"]["allocatedAt"]
            .as_i64()
            .is_some_and(|at| now.saturating_sub(at) >= REPLACE_AFTER_MS)
}
fn fenced() -> ApiError {
    ApiError::conflict("cloud_allocation_fenced")
}

impl RuntimeControl {
    /// `true` when this attempt replaced the computer; the job is due again.
    pub(super) async fn replace_unanswering_computer(
        &self,
        provider: &dyn AllocationProvider,
        job: &jobs::Job,
        workspace: &Value,
        operation: &Value,
        machine: &str,
    ) -> Result<bool, ApiError> {
        if !removing(workspace, operation, machine) {
            // A provider whose computers wait and start on their own has its
            // own bounds (`guest_start`).
            if provider.guest_start() || !due(workspace, operation, machine, clock_ms()) {
                return Ok(false);
            }
            // It may have connected since this attempt read it.
            if !self.begin_replacement(job, machine).await? {
                return Ok(false);
            }
        }
        match provider.remove(machine).await {
            Ok(()) | Err(ProviderError::NotFound) => {}
            Err(error) => return Err(provider_error(error)),
        }
        if provider
            .inspect_id(machine)
            .await
            .map_err(provider_error)?
            .is_some()
        {
            // Accepted, not finished: never a second computer beside it.
            return Err(ApiError::unavailable("cloud_provider_unavailable"));
        }
        self.finish_replacement(job, machine).await?;
        Ok(true)
    }
    async fn replacement_rows(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        job: &jobs::Job,
        now: i64,
    ) -> Result<(Value, Value), ApiError> {
        let (row, generation, _) = locked_workspace(tx, &job.resource_id).await?;
        let live: Option<String> = sqlx::query_scalar("SELECT job_id FROM zuse_rust_jobs WHERE job_id=$1 AND lease_token=$2 AND state='running' AND lease_expires_at>$3 AND resource_generation=$4 FOR UPDATE")
            .bind(&job.id).bind(&job.lease_token).bind(now).bind(generation).fetch_optional(&mut **tx).await?;
        let operation: Option<Value> = sqlx::query_scalar("SELECT to_jsonb(a) FROM zuse_rust_allocations a WHERE operation_id=$1 AND workspace_id=$2 AND generation=$3 FOR UPDATE")
            .bind(job.payload["operationId"].as_str()).bind(&job.resource_id).bind(generation).fetch_optional(&mut **tx).await?;
        let operation = operation.ok_or_else(fenced)?;
        if live.is_none()
            || generation != job.generation
            || blocked(&row)
            || row["desired_state"] != "ready"
            || row["request_config"]["rustAllocationOperationId"] != operation["operation_id"]
            || super::super::repair::leases_blocked(&row)
            || super::super::recreation::leases_blocked(&row)
        {
            return Err(fenced());
        }
        Ok((row, operation))
    }
    async fn begin_replacement(&self, job: &jobs::Job, machine: &str) -> Result<bool, ApiError> {
        let now = clock_ms();
        let mut tx = self.pool.begin().await?;
        let (row, operation) = self.replacement_rows(&mut tx, job, now).await?;
        if !due(&row, &operation, machine, now) {
            return Ok(false);
        }
        let id = required(&operation, "operation_id")?;
        let mut config = row["request_config"].clone();
        config[MARKER] = json!({"version":1,"state":"removing","operationId":id,
            "machineId":machine,"start":start(&row, &operation),"startedAt":now});
        self.renew_boot_grant_tx(&mut tx, &job.resource_id, id, job.generation, now)
            .await?;
        sqlx::query("UPDATE api_cloud_workspaces SET request_config=$2,revision=revision+1,updated_at=GREATEST(updated_at+1,$3) WHERE workspace_id=$1")
            .bind(&job.resource_id).bind(config).bind(now).execute(&mut *tx).await?;
        tx.commit().await?;
        tracing::warn!(workspace=%job.resource_id, operation=id, machine,
            "New computer never connected; replacing it with another one");
        Ok(true)
    }
    async fn finish_replacement(&self, job: &jobs::Job, machine: &str) -> Result<(), ApiError> {
        let now = clock_ms();
        let mut tx = self.pool.begin().await?;
        let (row, operation) = self.replacement_rows(&mut tx, job, now).await?;
        if !removing(&row, &operation, machine)
            || operation["machine_id"] != machine
            || row["provider_sandbox_id"] != machine
        {
            return Err(fenced());
        }
        let id = required(&operation, "operation_id")?;
        let name = format!(
            "zr-{}",
            hash(&format!(
                "{}\n{}\n{id}\n{machine}",
                job.resource_id, job.generation
            ))
        );
        let name = &name[..63];
        // No computer belongs to this start any more: the create journal says
        // so, and the next attempt looks the new name up before it creates.
        sqlx::query("UPDATE zuse_rust_allocations SET phase='creating',machine_id=NULL,machine_name=$2,updated_at=$3 WHERE operation_id=$1")
            .bind(id).bind(name).bind(now).execute(&mut *tx).await?;
        sqlx::query("UPDATE zuse_rust_provider_creates SET outcome='rejected',machine_id=NULL,machine_name=$2,updated_at=$3 WHERE operation_id=$1")
            .bind(id).bind(name).bind(now).execute(&mut *tx).await?;
        let mut config = row["request_config"].clone();
        config[MARKER]["state"] = json!("replaced");
        config[MARKER]["replacedAt"] = json!(now);
        for gone in [
            "rustPositiveCreateReceipt",
            "initialRuntimeBootstrapReceipt",
        ] {
            if let Some(config) = config.as_object_mut() {
                config.remove(gone);
            }
        }
        if let Some(timings) = config["startupTimings"].as_object_mut() {
            timings.remove("allocatedAt");
        }
        sqlx::query("UPDATE api_cloud_workspaces SET provider_sandbox_id=NULL,status_code='allocating',request_config=$2,revision=revision+1,updated_at=GREATEST(updated_at+1,$3) WHERE workspace_id=$1")
            .bind(&job.resource_id).bind(config).bind(now).execute(&mut *tx).await?;
        sqlx::query("UPDATE zuse_rust_jobs SET state='pending',due_at=$3,payload=payload-'launchedAt',last_error_code=NULL,max_attempts=max_attempts+1,lease_token=NULL,lease_expires_at=NULL,updated_at=$3 WHERE job_id=$1 AND lease_token=$2")
            .bind(&job.id).bind(&job.lease_token).bind(now).execute(&mut *tx).await?;
        tx.commit().await?;
        tracing::warn!(workspace=%job.resource_id, operation=id, machine,
            "Computer that never connected is removed; the start goes on with a new one");
        Ok(())
    }
    /// A fresh boot grant for this start: whatever held the old one can no
    /// longer connect.
    pub(super) async fn renew_boot_grant_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        workspace: &str,
        operation: &str,
        generation: i64,
        now: i64,
    ) -> Result<(), ApiError> {
        let boot = Zeroizing::new(format!(
            "rust_boot_{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        ));
        let sealed = self
            .master
            .seal_api(&boot_context(workspace, operation, generation), &boot)
            .map_err(|_| ApiError::unavailable("cloud_boot_grant_unavailable"))?;
        sqlx::query("UPDATE zuse_rust_allocations SET sealed_boot_token=$2,boot_expires_at=$3,updated_at=$4 WHERE operation_id=$1").bind(operation).bind(sealed).bind(now+BOOT_TTL).bind(now).execute(&mut **tx).await?;
        sqlx::query("UPDATE api_cloud_workspaces SET runtime_boot_token_hash=$2,runtime_boot_token_expires_at=$3 WHERE workspace_id=$1").bind(workspace).bind(hash(&boot)).bind(now+BOOT_TTL).execute(&mut **tx).await?;
        Ok(())
    }
}
