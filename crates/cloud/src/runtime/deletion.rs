//! Explicit deletion revokes execution first and reports completion only after physical cleanup.
use super::*;
use crate::providers::contract::{DesiredState, OperationState, ProviderOperation};
use crate::{
    jobs,
    providers::{Machine, ProviderError},
};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
pub const MIGRATION: &str = include_str!("../../migrations/0008_delete.sql");
pub const JOB_KIND: &str = "workspace-delete";
pub const TOMBSTONE_MS: i64 = 30 * 86400000;

/// What a deleted chat keeps until its tombstone expires: fences, and who
/// could see it, so exactly those members read it as deleted and a repeated
/// Delete is a no-op. Content and runtime settings are gone.
pub(crate) fn tombstone_config(row: &Value, generation: i64, operation: &Value) -> Value {
    let fence = mailbox::destruction_fence(row);
    let mut config = json!({"runtimeGeneration":generation,"gatewayEpoch":row["request_config"]["gatewayEpoch"],"runtimeRpcProtocol":"zuse-rpc-v1","destructionFence":fence,"cloudMailboxLifecycleDelivered":{"action":"delete","destructionFence":fence},"rustDeleteOperation":{"id":operation,"phase":"deleted"}});
    if let Some(policy) = row["request_config"].get("sharingPolicy") {
        config["sharingPolicy"] = policy.clone();
    }
    config
}
mod provider_stage;
fn failed() -> ApiError {
    ApiError::unavailable("cloud_workspace_delete_failed")
}
fn fenced() -> ApiError {
    ApiError::conflict("cloud_workspace_delete_fenced")
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Target {
    id: Option<String>,
    name: Option<String>,
    uncertain: bool,
    done: bool,
    #[serde(default)]
    delete_submitted: bool,
    #[serde(default)]
    delete_receipt: Option<ProviderOperation>,
}
/// Internal seam: the only production adapter is
/// [`crate::runtime::provider::RuntimeProvider`], which translates these calls
/// onto [`crate::providers::contract::Provider`]. Public only so the crate's
/// integration tests can fake it.
#[async_trait]
pub trait DeletionProvider: Send + Sync {
    /// The provider this adapter talks to; jobs whose workspace names another
    /// provider are fenced. No default: no adapter may silently claim one.
    fn provider_id(&self) -> &'static str;
    async fn find(&self, id_or_name: &str) -> Result<Option<Machine>, ProviderError>;
    async fn find_target(
        &self,
        id: Option<&str>,
        name: Option<&str>,
    ) -> Result<Option<Machine>, ProviderError> {
        self.find(id.or(name).ok_or(ProviderError::Rejected)?).await
    }
    async fn destroy(&self, id: &str) -> Result<(), ProviderError>;
    async fn destroy_receipt(&self, id: &str) -> Result<ProviderOperation, ProviderError> {
        self.destroy(id).await?;
        Ok(ProviderOperation {
            resource_id: id.into(),
            operation_id: None,
            desired: DesiredState::Deleted,
        })
    }
    async fn receipt_state(
        &self,
        receipt: &ProviderOperation,
    ) -> Result<OperationState, ProviderError> {
        crate::providers::contract::inspected(
            receipt,
            crate::providers::contract::Inspected::Only(DesiredState::Deleted),
            self.find(&receipt.resource_id),
        )
        .await
    }
}
/// An archive retirement found the computer had state to capture once it held
/// the lock; the archive is retried on the normal capture path.
pub(super) const ARCHIVE_STATE_CHANGED: &str = "cloud_archive_state_changed";
/// What a retirement keeps. Delete removes the computer and everything the
/// chat stored; archive removes only the computer (and any machine its start
/// created) and keeps the chat, its messages and its transcript, archived.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Retire {
    Delete,
    /// Archive of a computer with nothing to capture (its storage never
    /// committed): no backup is possible or needed, so the machine is
    /// deleted exactly like Delete does and the chat ends archived.
    Archive,
}
/// Whether this deletion job retires the computer of an archive rather than
/// deleting the workspace. Both the job and the workspace must say so.
pub(super) fn archive_retirement(row: &Value, job: &jobs::Job) -> bool {
    let operation = &row["request_config"]["rustDeleteOperation"];
    job.payload["archive"] == true
        && operation["archive"] == true
        && operation["id"] == job.payload["operationId"]
        && row["desired_state"] == "archived"
}
/// The workspace a deletion job may still act on.
pub(super) fn retiring(row: &Value, job: &jobs::Job) -> bool {
    row["desired_state"] == "deleted" || archive_retirement(row, job)
}
impl RuntimeControl {
    pub async fn delete_workspace(
        &self,
        id: &str,
        access: &crate::access::Access,
        command: Option<&str>,
        now: i64,
    ) -> Result<Value, ApiError> {
        self.retire_workspace(id, access, command, now, Retire::Delete, false)
            .await
    }
    pub async fn administrative_delete_workspace(
        &self,
        id: &str,
        access: &crate::access::Access,
        command: Option<&str>,
        now: i64,
    ) -> Result<Value, ApiError> {
        access.require_workspace_administration()?;
        self.retire_workspace(id, access, command, now, Retire::Delete, true)
            .await?;
        Ok(json!({"resourceId":id,"requestedAction":"delete","accepted":true}))
    }
    pub(super) async fn retire_workspace(
        &self,
        id: &str,
        access: &crate::access::Access,
        command: Option<&str>,
        now: i64,
        mode: Retire,
        administrative: bool,
    ) -> Result<Value, ApiError> {
        if command.is_some_and(|s| s.is_empty() || s.len() > 128 || s.chars().any(char::is_control))
        {
            return Err(ApiError::bad_request("invalid_lifecycle_command_id"));
        }
        if !administrative {
            self.scope_admission(access).await?;
            self.scope_access(id, Some(&access.actor.account_id), true)
                .await?;
        }
        let mut tx = self.pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(format!("cloud-create:{}", access.owner_id))
            .execute(&mut *tx)
            .await?;
        sqlx::query("SELECT generation FROM zuse_rust_control_owners WHERE resource_kind='workspace' AND resource_id=$1 AND backend='rust' FOR UPDATE").bind(id).fetch_optional(&mut *tx).await?;
        let (row, generation, epoch) = locked_workspace(&mut tx, id).await?;
        if row["account_id"] != access.owner_id {
            return Err(ApiError::not_found("cloud_workspace_not_found"));
        }
        // Deleting a shared chat stays with its creator; Edit does not grant it.
        let operation = if administrative {
            crate::access::ChatOperation::AdminCleanup
        } else {
            crate::access::ChatOperation::DeleteOrArchive
        };
        crate::access::WorkspaceChat::from_row(&row)?.authorize(access, operation)?;
        let ready: bool = crate::db::schema::present_in(
            &mut *tx,
            "SELECT to_regclass('zuse_rust_deletions') IS NOT NULL",
        )
        .await?;
        if !ready {
            return Err(ApiError::unavailable("cloud_delete_schema_not_ready"));
        }
        let prior: Option<String> = sqlx::query_scalar(
            "SELECT operation_id FROM zuse_rust_deletions WHERE workspace_id=$1",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(operation) = prior {
            sqlx::query("UPDATE zuse_rust_jobs SET state='pending',attempts=0,due_at=$3,updated_at=$3,last_error_code=NULL WHERE kind=$1 AND resource_id=$2 AND payload->>'operationId'=$4 AND state='failed'").bind(JOB_KIND).bind(id).bind(now).bind(operation).execute(&mut *tx).await?;
            tx.commit().await?;
            return Ok(crate::store::Workspace { row }.public());
        }
        let controller = super::resolver::Controller::of(&row);
        let supported = match controller {
            super::resolver::Controller::Managed(_) => true,
            super::resolver::Controller::Connection { .. } => self.provider_connections.is_some(),
            super::resolver::Controller::Legacy => false,
        };
        if !supported
            || row["request_config"]["runtimeRpcProtocol"] != zuse_protocol::cloud_gateway::RUST_RPC
        {
            return Err(ApiError::conflict("cloud_delete_runtime_update_required"));
        }
        // Archive retires a machine only while it still has nothing to
        // capture. Its storage can commit after the archive check released
        // its lock and before this one was taken; deleting it then would lose
        // that state, so refuse and let the normal archive path capture it.
        if mode == Retire::Archive && !super::lifecycle::nothing_to_capture(&row) {
            return Err(ApiError::conflict(ARCHIVE_STATE_CHANGED));
        }
        // An archive keeps every object: only Delete purges them.
        if mode == Retire::Delete
            && !self
                .transcript_objects
                .as_ref()
                .is_some_and(|o| o.supports_purge())
        {
            return Err(ApiError::unavailable("cloud_object_purge_unsupported"));
        }
        let next = generation.checked_add(1).ok_or_else(fenced)?;
        let next_epoch = epoch.checked_add(1).ok_or_else(fenced)?;
        let fence = mailbox::destruction_fence(&row)
            .checked_add(1)
            .filter(|f| *f <= 9007199254740991)
            .ok_or_else(fenced)?;
        let operation = uuid::Uuid::new_v4().to_string();
        let command = command
            .map(str::to_owned)
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let archive = mode == Retire::Archive;
        let digest = self.master.digest_api(
            &format!(
                "{}-workspace:{id}",
                if archive { "archive" } else { "delete" }
            ),
            &command,
        );
        // The creation idempotency key is released only by a real deletion.
        let idempotency = row["idempotency_key"]
            .as_str()
            .filter(|_| !archive)
            .map(|key| self.delete_idempotency(&access.owner_id, key));
        sqlx::query("INSERT INTO zuse_rust_deletions(workspace_id,account_id,operation_id,command_digest,idempotency_digest,generation,phase,requested_at) VALUES($1,$2,$3,$4,$5,$6,'providers',$7)").bind(id).bind(&access.owner_id).bind(&operation).bind(digest).bind(idempotency).bind(next).bind(now).execute(&mut *tx).await?;
        sqlx::query("UPDATE zuse_rust_control_owners SET generation=$2,updated_at=$3 WHERE resource_kind='workspace' AND resource_id=$1 AND backend='rust'").bind(id).bind(next).bind(now).execute(&mut *tx).await?;
        let mut config = row["request_config"].clone();
        config["runtimeGeneration"] = json!(next);
        config["gatewayEpoch"] = json!(next_epoch);
        config["destructionFence"] = json!(fence);
        if archive {
            config["rustDeleteOperation"] =
                json!({"id":operation,"phase":"providers","archive":true});
            super::intern_threads::archived_tx(&mut tx, id, now).await?;
            // Nothing will run its turns again: settle them for review,
            // as archiving a failed setup does.
            if crate::db::schema::present_in(
                &mut *tx,
                "SELECT to_regclass('zuse_rust_task_command_execution') IS NOT NULL AND to_regclass('zuse_rust_account_event_outbox') IS NOT NULL",
            )
            .await?
            {
                let ended = lifecycle::backstop::settle_lost_turns_tx(
                    &mut tx,
                    &row,
                    crate::runtime::messages::transitions::Lost::ProcessGone,
                    now,
                )
                .await?;
                self.queue_intern_reports_tx(&mut tx, id, &ended, now)
                    .await?;
            }
            sqlx::query("UPDATE api_cloud_workspaces SET state='archiving',desired_state='archived',runtime_state='offline',runtime_boot_token_hash=NULL,runtime_boot_token_expires_at=NULL,runtime_credential_hash=NULL,request_config=$2,status_code='archive-retiring-computer',archive_requested_at=$3,archive_delete_at=$4,revision=revision+1,updated_at=GREATEST(updated_at+1,$3) WHERE workspace_id=$1")
                .bind(id).bind(config).bind(now).bind(now.saturating_add(zuse_protocol::cloud::ARCHIVE_RETENTION_MS)).execute(&mut *tx).await?;
        } else {
            config["rustDeleteOperation"] = json!({"id":operation,"phase":"providers"});
            config["cloudMailboxLifecyclePending"] =
                json!({"action":"delete","destructionFence":fence});
            if crate::db::schema::present_in(
                &mut *tx,
                "SELECT to_regclass('zuse_rust_message_events') IS NOT NULL",
            )
            .await?
            {
                use crate::runtime::messages::transitions::{DELETED, deleted_tx};
                let (ended, waiting) = deleted_tx(&mut tx, id, now).await?;
                self.queue_intern_reports_tx(&mut tx, id, &ended, now)
                    .await?;
                super::intern_threads::never_begun_tx(&mut tx, id, &waiting, DELETED, now).await?;
            }
            sqlx::query("UPDATE api_cloud_workspaces SET state='deleting',desired_state='deleted',runtime_state='offline',runtime_boot_token_hash=NULL,runtime_boot_token_expires_at=NULL,runtime_credential_hash=NULL,request_config=$2,status_code='delete-pending',revision=revision+1,updated_at=GREATEST(updated_at+1,$3) WHERE workspace_id=$1").bind(id).bind(config).bind(now).execute(&mut *tx).await?;
        }
        sqlx::query("DELETE FROM zuse_rust_gateway_leases WHERE workspace_id=$1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE zuse_rust_jobs SET state='completed',payload='{}',lease_token=NULL,lease_expires_at=NULL,last_error_code='workspace_deleted',updated_at=$2 WHERE resource_id=$1 AND kind LIKE 'workspace-%'").bind(id).bind(now).execute(&mut *tx).await?;
        jobs::enqueue(
            &mut tx,
            &format!("delete:{operation}"),
            JOB_KIND,
            id,
            next,
            &if archive {
                json!({"operationId":operation,"archive":true})
            } else {
                json!({"operationId":operation})
            },
            now,
        )
        .await?;
        let (row, _, _) = locked_workspace(&mut tx, id).await?;
        tx.commit().await?;
        Ok(crate::store::Workspace { row }.public())
    }
    pub(super) fn delete_idempotency(&self, account: &str, key: &str) -> String {
        self.master
            .digest_api(&format!("deleted-workspace-idempotency:{account}"), key)
    }
    pub async fn delete_once(
        &self,
        provider: &dyn DeletionProvider,
        now: i64,
    ) -> Result<bool, ApiError> {
        let ready: bool = crate::db::schema::present(
            &self.pool,
            "SELECT to_regclass('zuse_rust_deletions') IS NOT NULL",
        )
        .await?;
        if !ready {
            return Ok(false);
        }
        let Some(job) = jobs::claim(&self.pool, JOB_KIND, "workspace", now, 120000).await? else {
            return Ok(false);
        };
        self.delete_claimed(provider, &job, now).await?;
        Ok(true)
    }
    pub async fn delete_registry_once(
        &self,
        registry: &crate::providers::registry::Registry,
        now: i64,
    ) -> Result<bool, ApiError> {
        let Some(job) = jobs::claim(&self.pool, JOB_KIND, "workspace", now, 120000).await? else {
            return Ok(false);
        };
        let provider = self.provider_for_job(registry, &job).await?;
        self.delete_claimed(&provider, &job, now).await?;
        Ok(true)
    }
    pub(in crate::runtime) async fn delete_claimed(
        &self,
        provider: &dyn DeletionProvider,
        job: &jobs::Job,
        now: i64,
    ) -> Result<(), ApiError> {
        let result = self.delete_step(provider, job, now).await;
        if let Err(error) = &result {
            jobs::retry(
                &self.pool,
                &job,
                chrono::Utc::now().timestamp_millis(),
                error.code,
            )
            .await?;
            sqlx::query("UPDATE api_cloud_workspaces SET status_code=$3,revision=revision+1 WHERE workspace_id=$1 AND (desired_state='deleted' AND state='deleting' OR desired_state='archived' AND state='archiving' AND request_config#>>'{rustDeleteOperation,archive}'='true') AND EXISTS(SELECT 1 FROM zuse_rust_control_owners WHERE resource_kind='workspace' AND resource_id=$1 AND backend='rust' AND generation=$2)").bind(&job.resource_id).bind(job.generation).bind(error.code).execute(&self.pool).await?;
        }
        result
    }
    async fn delete_step(
        &self,
        provider: &dyn DeletionProvider,
        job: &jobs::Job,
        now: i64,
    ) -> Result<(), ApiError> {
        let effects = match effects::Guard::acquire(&job.resource_id) {
            Ok(guard) => guard,
            Err(e) if e.code == "cloud_workspace_effects_busy" => {
                let mut tx = self.pool.begin().await?;
                let (row, generation, _) = locked_workspace(&mut tx, &job.resource_id).await?;
                recovery::active_job(&mut tx, job).await?;
                if generation != job.generation || !retiring(&row, job) {
                    return Err(fenced());
                }
                sqlx::query("UPDATE api_cloud_workspaces SET status_code='delete-waiting-for-execution' WHERE workspace_id=$1").bind(&job.resource_id).execute(&mut *tx).await?;
                recovery::defer(&mut tx, job, false, now).await?;
                tx.commit().await?;
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        let mut tx = self.pool.begin().await?;
        let (row, generation, _) = locked_workspace(&mut tx, &job.resource_id).await?;
        recovery::active_job(&mut tx, job).await?;
        if generation != job.generation || !retiring(&row, job) {
            return Err(fenced());
        }
        if row["provider"] != provider.provider_id() {
            return Err(ApiError::conflict("cloud_provider_identity_mismatch"));
        }
        let deletion:Value=sqlx::query_scalar("SELECT to_jsonb(d) FROM zuse_rust_deletions d WHERE workspace_id=$1 AND operation_id=$2 AND generation=$3 FOR UPDATE").bind(&job.resource_id).bind(job.payload["operationId"].as_str()).bind(job.generation).fetch_one(&mut *tx).await?;
        if deletion["phase"] == "providers" {
            let mut targets: Vec<Target> =
                serde_json::from_value(deletion["targets"].clone()).map_err(|_| fenced())?;
            if targets.is_empty() {
                targets = collect(&mut tx, &row).await?;
            }
            tx.commit().await?;
            return self
                .delete_provider_stage(provider, job, targets, now)
                .await;
        }
        if deletion["phase"] == "objects" {
            tx.commit().await?;
            return self.delete_objects_stage(job, now).await;
        }
        let complete = match deletion["phase"].as_str() {
            Some("metadata") => {
                effects.purge()?;
                purge_metadata(&mut tx, &job.resource_id).await?;
                let config = tombstone_config(&row, job.generation, &deletion["operation_id"]);
                sqlx::query("UPDATE api_cloud_workspaces SET state='deleted',desired_state='deleted',status_code='deleted',runtime_state='offline',provider_sandbox_id=NULL,runtime_boot_token_hash=NULL,runtime_boot_token_expires_at=NULL,runtime_credential_hash=NULL,wrapped_transcript_key=NULL,request_config=$2,branch='',base_ref='',archive_requested_at=NULL,archive_delete_at=NULL,deleted_at=$3,deletion_tombstone_expires_at=$4,revision=revision+1,updated_at=GREATEST(updated_at+1,$3),next_action_at=9007199254740991 WHERE workspace_id=$1").bind(&job.resource_id).bind(config).bind(now).bind(now+TOMBSTONE_MS).execute(&mut *tx).await?;
                if row.get("idempotency_key").is_some() {
                    sqlx::query(
                        "UPDATE api_cloud_workspaces SET idempotency_key=$2 WHERE workspace_id=$1",
                    )
                    .bind(&job.resource_id)
                    .bind(format!("deleted:{}", job.resource_id))
                    .execute(&mut *tx)
                    .await?;
                }
                sqlx::query("UPDATE zuse_rust_deletions SET phase='deleted',targets='[]',completed_at=$2,expires_at=$3 WHERE workspace_id=$1").bind(&job.resource_id).bind(now).bind(now+TOMBSTONE_MS).execute(&mut *tx).await?;
                true
            }
            Some("deleted") => true,
            _ => return Err(fenced()),
        };
        if !complete {
            let phase: String =
                sqlx::query_scalar("SELECT phase FROM zuse_rust_deletions WHERE workspace_id=$1")
                    .bind(&job.resource_id)
                    .fetch_one(&mut *tx)
                    .await?;
            let status = match phase.as_str() {
                "providers" => "delete-provider-cleanup",
                "objects" => "delete-purging-data",
                "metadata" => "delete-clearing-metadata",
                _ => return Err(fenced()),
            };
            sqlx::query("UPDATE api_cloud_workspaces SET status_code=$2,request_config=jsonb_set(request_config,'{rustDeleteOperation}',$3),revision=revision+1,updated_at=GREATEST(updated_at+1,$4) WHERE workspace_id=$1").bind(&job.resource_id).bind(status).bind(json!({"id":deletion["operation_id"],"phase":phase})).bind(now).execute(&mut *tx).await?;
        }
        recovery::defer(&mut tx, job, complete, now).await?;
        tx.commit().await?;
        Ok(())
    }
}
async fn collect(tx: &mut Transaction<'_, Postgres>, row: &Value) -> Result<Vec<Target>, ApiError> {
    let id = required(row, "workspace_id")?;
    let mut targets = Vec::<Target>::new();
    if let Some(source) = row["provider_sandbox_id"].as_str() {
        targets.push(Target {
            id: Some(source.into()),
            name: None,
            uncertain: false,
            done: false,
            delete_submitted: false,
            delete_receipt: None,
        });
    }
    let records:Vec<Value>=sqlx::query_scalar("SELECT jsonb_build_object('id',machine_id,'name',machine_name,'uncertain',false) FROM zuse_rust_allocations WHERE workspace_id=$1 UNION ALL SELECT jsonb_build_object('id',machine_id,'name',machine_name,'uncertain',false) FROM zuse_rust_restores WHERE workspace_id=$1 UNION ALL SELECT jsonb_build_object('id',source_machine_id,'name',NULL,'uncertain',false) FROM zuse_rust_recovery_operations WHERE workspace_id=$1 UNION ALL SELECT jsonb_build_object('id',machine_id,'name',machine_name,'uncertain',outcome IN ('pending','unknown')) FROM zuse_rust_provider_creates WHERE workspace_id=$1").bind(id).fetch_all(&mut **tx).await?;
    for record in records {
        let target = Target {
            id: record["id"].as_str().map(str::to_owned),
            name: record["name"].as_str().map(str::to_owned),
            uncertain: record["uncertain"] == true,
            done: false,
            delete_submitted: false,
            delete_receipt: None,
        };
        if target.id.is_none() && target.name.is_none() {
            continue;
        }
        if let Some(existing) = targets.iter_mut().find(|t| {
            target.id.is_some() && t.id == target.id
                || target.name.is_some() && t.name == target.name
        }) {
            existing.uncertain |= target.uncertain;
            if existing.name.is_none() {
                existing.name = target.name;
            }
            if existing.id.is_none() {
                existing.id = target.id;
            }
        } else {
            targets.push(target)
        }
    }
    Ok(targets)
}
pub(super) async fn purge_metadata(
    tx: &mut Transaction<'_, Postgres>,
    id: &str,
) -> Result<(), ApiError> {
    // Names are a fixed schema inventory, never supplied by a caller. Financial usage/settlement is retained.
    // Unknown physical object writes deliberately survive this inventory: a
    // remote PUT can finish after these FK-backed ciphertext rows disappear.
    for table in [
        "zuse_rust_zapper_snapshots",
        "zuse_rust_zapper_drive_roots",
        "zuse_rust_zapper_drive_writes",
        "zuse_rust_task_command_execution",
        "zuse_rust_task_command_queue",
        "zuse_rust_task_command_actions",
        "zuse_rust_task_command_sessions",
        "zuse_rust_task_command_policies",
        "zuse_rust_task_asset_chunks",
        "zuse_rust_tool_output_chunks",
        "zuse_rust_tool_output_refs",
        "zuse_rust_preparation_logs",
        "zuse_rust_task_history_messages",
        "zuse_rust_task_history_sessions",
        "zuse_rust_task_admissions",
        "api_cloud_workspace_launch_intents",
        "api_cloud_transcript_checkpoints",
        "api_cloud_workspace_runtime_summaries",
        "api_cloud_workspace_api_messages",
        "api_cloud_workspace_api_turn_receipts",
        "api_cloud_workspace_command_receipts",
        "zuse_rust_mailbox_commands",
        "zuse_rust_mailboxes",
        "zuse_rust_restores",
        "zuse_rust_recovery_operations",
        "zuse_rust_allocations",
        "zuse_rust_lifecycle_operations",
        "zuse_rust_provider_creates",
        "zuse_rust_gateway_leases",
        "zuse_rust_launch_asset_holds",
        "zuse_rust_launch_assets",
        "zuse_rust_launch_staging",
    ] {
        let exists: bool = sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
            .bind(table)
            .fetch_one(&mut **tx)
            .await?;
        if exists {
            sqlx::query(&format!("DELETE FROM {table} WHERE workspace_id=$1"))
                .bind(id)
                .execute(&mut **tx)
                .await?;
        }
    }
    if crate::db::schema::present_in(
        &mut **tx,
        "SELECT to_regclass('zuse_rust_zapper_threads') IS NOT NULL",
    )
    .await?
    {
        sqlx::query(
            "DELETE FROM zuse_rust_zapper_threads WHERE child_workspace=$1 OR parent_workspace=$1",
        )
        .bind(id)
        .execute(&mut **tx)
        .await?;
    }
    // Preserve unknown remote-write receipts and bring their next cleanup
    // forward after the final tombstone. Never delete them with FK metadata.
    let intents: bool = crate::db::schema::present_in(
        &mut **tx,
        "SELECT to_regclass('zuse_rust_object_write_intents') IS NOT NULL",
    )
    .await?;
    if intents {
        sqlx::query("UPDATE zuse_rust_object_write_intents SET next_reconcile_at=LEAST(next_reconcile_at,$2) WHERE workspace_id=$1").bind(id).bind(chrono::Utc::now().timestamp_millis()).execute(&mut **tx).await?;
    }
    sqlx::query(
        "DELETE FROM zuse_rust_jobs WHERE resource_id=$1 AND kind LIKE 'workspace-%' AND kind<>$2",
    )
    .bind(id)
    .bind(JOB_KIND)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tombstone_tests {
    use super::*;
    use crate::access::{Access, Permission, Scope};
    use crate::auth::{Membership, MembershipRole, Principal};

    fn member(user: &str, membership: &str) -> Access {
        Access {
            actor: Principal {
                account_id: user.into(),
            },
            scope: Scope::Organization {
                organization_id: "team".into(),
            },
            owner_id: "organization:team".into(),
            membership: Some(Membership {
                id: membership.into(),
                user_id: user.into(),
                organization_id: "team".into(),
                status: "active".into(),
                role: MembershipRole {
                    slug: "member".into(),
                },
            }),
        }
    }

    #[test]
    fn a_deleted_team_chat_keeps_who_could_see_it() {
        let row = json!({"request_config":{
            "title":"secret plan","model":"managed/kimi","gatewayEpoch":"e",
            "sharingPolicy":{"creatorSubject":"alice","creatorMembershipId":"alice-member","audience":"organization","permission":"view","grants":[],"revision":2}
        }});
        let config = tombstone_config(&row, 7, &json!("op"));
        assert!(config.get("title").is_none() && config.get("model").is_none());
        let owner = "organization:team";
        // The creator may repeat Delete; a member who could see it reads it.
        member("alice", "alice-member")
            .require_workspace_creator(owner, &config)
            .unwrap();
        assert_eq!(
            member("bob", "bob-member")
                .workspace_permission(owner, &config)
                .unwrap(),
            Permission::View
        );
        assert_eq!(
            member("bob", "bob-member")
                .require_workspace_creator(owner, &config)
                .unwrap_err()
                .code,
            "workspace_access_denied"
        );
    }
}
