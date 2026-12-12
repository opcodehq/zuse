//! Owner-bound ciphertext is authenticated and resealed before any ownership write.
//! The transcript content key and immutable financial/provider receipts never change.
use super::*;
use crate::crypto::MasterKey;
use sqlx::{Postgres, Transaction};

pub(super) struct ResourceCutover {
    writes: Vec<(&'static str, &'static str, String, String)>,
    pub blockers: Vec<Value>,
    pub counts: serde_json::Map<String, Value>,
}
async fn present(tx: &mut Transaction<'_, Postgres>, table: &str) -> Result<bool, ApiError> {
    sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
        .bind(table)
        .fetch_one(&mut **tx)
        .await
        .map_err(Into::into)
}
fn unavailable() -> ApiError {
    ApiError::conflict("billing_cutover_ciphertext_authentication_failed")
}
impl BillingControl {
    pub fn with_workspace_cutover_github_from_env(
        mut self,
        access: crate::access::Access,
    ) -> anyhow::Result<Self> {
        if let Some(authority) = crate::github::native::NativeGithub::from_env(self.pool.clone())? {
            self.cutover_github = Some((authority, access));
        }
        Ok(self)
    }
    /// The GitHub authority a cutover proves installation ownership with,
    /// acting as `access` (an administrator of the destination workspace).
    pub(crate) fn with_workspace_cutover_github(
        mut self,
        authority: Arc<crate::github::native::NativeGithub>,
        access: crate::access::Access,
    ) -> Self {
        self.cutover_github = Some((authority, access));
        self
    }
    /// Only operator cutover commands install this key. Ordinary financial
    /// service instances never gain credential-vault decryption capability.
    pub fn with_workspace_cutover_key(mut self, key: MasterKey) -> Self {
        self.cutover_master = Some(Arc::new(key));
        self
    }
}
impl ResourceCutover {
    pub async fn prepare(
        tx: &mut Transaction<'_, Postgres>,
        source: &str,
        target: &str,
        resources: &[Value],
        master: Option<&MasterKey>,
        now: i64,
    ) -> Result<Self, ApiError> {
        let mut plan = Self {
            writes: vec![],
            blockers: vec![],
            counts: serde_json::Map::new(),
        };
        let ids: Vec<&str> = resources
            .iter()
            .filter_map(|r| r["workspace_id"].as_str())
            .collect();
        for table in [
            "cloud_environment_versions",
            "cloud_machine_versions",
            "zuse_rust_workload_secrets",
            "zuse_rust_task_command_policies",
        ] {
            if present(tx, table).await? {
                let count: i64 =
                    sqlx::query_scalar(&format!("SELECT count(*) FROM {table} WHERE owner_id=$1"))
                        .bind(target)
                        .fetch_one(&mut **tx)
                        .await?;
                if count > 0 {
                    plan.blockers.push(json!({"table":table,"rows":count,"code":"billing_cutover_destination_not_empty"}));
                }
            }
        }
        for resource in resources {
            if let Some(cipher) = resource["wrapped_transcript_key"].as_str() {
                let id = resource["workspace_id"].as_str().ok_or_else(unavailable)?;
                match master {
                    Some(key) => {
                        let raw = key.open_transcript_key(source,id,cipher).map_err(|_|unavailable())?;
                        let sealed = key.seal(format!("zuse-cloud-transcript-wrapping-v1\n{target}\n{id}").as_bytes(),raw.as_bytes()).map_err(|_|unavailable())?;
                        plan.writes.push(("api_cloud_workspaces","wrapped_transcript_key",id.into(),sealed));
                    }
                    None => plan.blockers.push(json!({"table":"api_cloud_workspaces","rows":1,"code":"billing_cutover_data_key_required"})),
                }
            }
        }
        for (table, column) in [
            ("zuse_rust_task_admissions", "ciphertext"),
            ("zuse_rust_task_history_sessions", "ciphertext"),
            ("zuse_rust_task_history_messages", "ciphertext"),
            ("zuse_rust_preparation_logs", "ciphertext"),
            ("zuse_rust_tool_output_chunks", "ciphertext"),
            ("zuse_rust_task_command_policies", "ciphertext"),
            ("zuse_rust_task_command_sessions", "metadata_ciphertext"),
            ("zuse_rust_task_command_queue", "ciphertext"),
            (
                "zuse_rust_task_command_execution",
                "presentation_ciphertext",
            ),
            ("api_cloud_workspace_launch_intents", "ciphertext"),
        ] {
            if !present(tx, table).await? {
                continue;
            }
            let rows:Vec<Value> = sqlx::query_scalar(&format!("SELECT to_jsonb(r)||jsonb_build_object('cutoverTid',r.ctid::text) FROM {table} r WHERE workspace_id=ANY($1) FOR UPDATE")).bind(&ids).fetch_all(&mut **tx).await?;
            plan.counts.insert(table.into(), json!(rows.len()));
            for row in rows {
                // Object ciphertext cannot be safely relabelled from its SQL
                // receipt. It needs the existing object-store authority.
                if table == "zuse_rust_tool_output_chunks" && !row["object_key"].is_null() {
                    plan.blockers.push(json!({"table":table,"rows":1,"code":"billing_cutover_object_store_rewrap_required"}));
                    continue;
                }
                let Some(cipher) = row[column].as_str() else {
                    continue;
                };
                let Some(key) = master else {
                    plan.blockers.push(
                        json!({"table":table,"rows":1,"code":"billing_cutover_data_key_required"}),
                    );
                    continue;
                };
                let id = row["workspace_id"].as_str().ok_or_else(unavailable)?;
                let context = |owner: &str| -> Result<String, ApiError> {
                    let text = |name: &str| row[name].as_str().ok_or_else(unavailable);
                    Ok(match table {
                        "zuse_rust_task_admissions" => format!("task-admission:{owner}:{id}"),
                        "zuse_rust_task_history_sessions" => {
                            format!("task-history:{owner}:{id}:{}:metadata", text("session_id")?)
                        }
                        "zuse_rust_task_history_messages" => format!(
                            "task-history:{owner}:{id}:{}:{}",
                            text("session_id")?,
                            row["message_sequence"].as_i64().ok_or_else(unavailable)?
                        ),
                        "zuse_rust_preparation_logs" => {
                            format!("preparation-log:{owner}:{id}:{}", text("operation_id")?)
                        }
                        "zuse_rust_tool_output_chunks" => format!(
                            "tool-output:{owner}:{id}:{}:{}",
                            text("blob_ref")?,
                            row["byte_offset"].as_i64().ok_or_else(unavailable)?
                        ),
                        "zuse_rust_task_command_policies" => format!(
                            "task-command-v2:{owner}:{id}::policy:{}",
                            row["policy_revision"].as_i64().ok_or_else(unavailable)?
                        ),
                        "zuse_rust_task_command_sessions" => format!(
                            "task-command-v2:{owner}:{id}:{}:session:metadata",
                            text("session_id")?
                        ),
                        "zuse_rust_task_command_queue" => format!(
                            "task-command-v2:{owner}:{id}:{}:queue:{}",
                            text("session_id")?,
                            text("queue_id")?
                        ),
                        "zuse_rust_task_command_execution" => format!(
                            "task-command-v2:{owner}:{id}:{}:presentation:{}",
                            text("session_id")?,
                            text("command_id")?
                        ),
                        "api_cloud_workspace_launch_intents" => {
                            format!("zuse-cloud-workspace-launch-intent-v1\n{owner}\n{id}")
                        }
                        _ => return Err(unavailable()),
                    })
                };
                let old = context(source)?;
                let new = context(target)?;
                let raw = if table == "api_cloud_workspace_launch_intents" {
                    key.open(old.as_bytes(), cipher)
                } else {
                    key.open_api(&old, cipher)
                }
                .map_err(|_| unavailable())?;
                let sealed = if table == "api_cloud_workspace_launch_intents" {
                    key.seal(new.as_bytes(), &raw)
                } else {
                    key.seal_api(&new, std::str::from_utf8(&raw).map_err(|_| unavailable())?)
                }
                .map_err(|_| unavailable())?;
                plan.writes.push((
                    table,
                    column,
                    row["cutoverTid"].as_str().ok_or_else(unavailable)?.into(),
                    sealed,
                ));
                if table == "zuse_rust_tool_output_chunks" {
                    let fingerprint =
                        key.digest_api(&new, std::str::from_utf8(&raw).map_err(|_| unavailable())?);
                    plan.writes.push((
                        table,
                        "fingerprint",
                        row["cutoverTid"].as_str().ok_or_else(unavailable)?.into(),
                        fingerprint,
                    ));
                }
            }
        }
        if present(tx, "zuse_rust_workload_secrets").await? {
            let rows:Vec<Value>=sqlx::query_scalar("SELECT to_jsonb(r)||jsonb_build_object('cutoverTid',r.ctid::text) FROM zuse_rust_workload_secrets r WHERE owner_id=$1 FOR UPDATE").bind(source).fetch_all(&mut **tx).await?;
            plan.counts
                .insert("zuse_rust_workload_secrets".into(), json!(rows.len()));
            for row in rows {
                let Some(cipher) = row["ciphertext"].as_str() else {
                    continue;
                };
                let Some(key) = master else {
                    plan.blockers.push(json!({"table":"zuse_rust_workload_secrets","rows":1,"code":"billing_cutover_data_key_required"}));
                    continue;
                };
                let context = |owner: &str| {
                    format!(
                        "workload-secret:{owner}:{}:{}:{}",
                        row["project_id"].as_str().unwrap_or_default(),
                        row["secret_id"].as_str().unwrap_or_default(),
                        row["revision"].as_i64().unwrap_or_default()
                    )
                };
                let raw = key
                    .open_api(&context(source), cipher)
                    .map_err(|_| unavailable())?;
                let sealed = key
                    .seal_api(
                        &context(target),
                        std::str::from_utf8(&raw).map_err(|_| unavailable())?,
                    )
                    .map_err(|_| unavailable())?;
                plan.writes.push((
                    "zuse_rust_workload_secrets",
                    "ciphertext",
                    row["cutoverTid"].as_str().ok_or_else(unavailable)?.into(),
                    sealed,
                ));
            }
        }
        // Launch assets are encrypted in object storage, while grant receipts
        // carry historical actor/device authority. Neither is a portable key.
        for table in [
            "zuse_rust_launch_assets",
            "zuse_rust_provider_grant_receipts",
        ] {
            if present(tx, table).await? {
                let sql = if table == "zuse_rust_provider_grant_receipts" {
                    format!(
                        "SELECT count(*) FROM {table} WHERE workspace_id=ANY($1) AND expires_at>{now}"
                    )
                } else {
                    format!("SELECT count(*) FROM {table} WHERE workspace_id=ANY($1)")
                };
                let count: i64 = sqlx::query_scalar(&sql)
                    .bind(&ids)
                    .fetch_one(&mut **tx)
                    .await?;
                if count > 0 {
                    plan.blockers.push(json!({"table":table,"rows":count,"code":if table=="zuse_rust_launch_assets"{"billing_cutover_object_store_rewrap_required"}else{"billing_cutover_provider_grant_retirement_required"}}));
                }
            }
        }
        for (table, filter) in [
            (
                "zuse_rust_task_command_queue",
                "state IN ('queued','claimed')",
            ),
            (
                "zuse_rust_task_command_execution",
                "state NOT IN ('completed','cancelled','failed')",
            ),
            (
                "zuse_rust_mailbox_commands",
                "state NOT IN ('applied','rejected','expired','cancelled')",
            ),
        ] {
            if present(tx, table).await? {
                let count: i64 = sqlx::query_scalar(&format!(
                    "SELECT count(*) FROM {table} WHERE workspace_id=ANY($1) AND {filter}"
                ))
                .bind(&ids)
                .fetch_one(&mut **tx)
                .await?;
                if count > 0 {
                    plan.blockers.push(json!({"table":table,"rows":count,"code":"billing_cutover_commands_must_be_drained"}));
                }
            }
        }
        if present(tx, "api_cloud_workspace_api_messages").await? {
            let count: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM api_cloud_workspace_api_messages WHERE workspace_id=ANY($1)",
            )
            .bind(&ids)
            .fetch_one(&mut **tx)
            .await?;
            if count > 0 {
                plan.blockers.push(json!({"table":"api_cloud_workspace_api_messages","rows":count,"code":"billing_cutover_legacy_message_rewrap_required"}));
            }
        }
        Ok(plan)
    }
    pub async fn apply(
        self,
        tx: &mut Transaction<'_, Postgres>,
        source: &str,
        target: &str,
    ) -> Result<(), ApiError> {
        let mut rows = std::collections::BTreeMap::<_, Vec<_>>::new();
        for (table, column, id, value) in self.writes {
            rows.entry((table, id)).or_default().push((column, value));
        }
        for ((table, id), columns) in rows {
            let sets = columns
                .iter()
                .enumerate()
                .map(|(i, (column, _))| format!("{column}=${}", i + 1))
                .collect::<Vec<_>>()
                .join(",");
            let predicate = if table == "api_cloud_workspaces" {
                format!("workspace_id=${}", columns.len() + 1)
            } else {
                format!("ctid=${}::tid", columns.len() + 1)
            };
            let sql = format!("UPDATE {table} SET {sets} WHERE {predicate}");
            let mut query = sqlx::query(&sql);
            for (_, value) in columns {
                query = query.bind(value);
            }
            let result = query.bind(id).execute(&mut **tx).await?;
            if result.rows_affected() != 1 {
                return Err(ApiError::conflict("billing_cutover_ciphertext_changed"));
            }
        }
        for table in [
            "cloud_environment_versions",
            "cloud_machine_versions",
            "zuse_rust_workload_secrets",
            "zuse_rust_task_command_policies",
        ] {
            if present(tx, table).await? {
                sqlx::query(&format!("UPDATE {table} SET owner_id=$2 WHERE owner_id=$1"))
                    .bind(source)
                    .bind(target)
                    .execute(&mut **tx)
                    .await?;
            }
        }
        // Edit leases issued under a personal ownership context cannot survive
        // the transfer. Content stays intact and a new lease can be acquired.
        if present(tx, "zuse_rust_task_command_queue").await? {
            sqlx::query("UPDATE zuse_rust_task_command_queue SET edit_lease_hash=NULL,edit_actor_id=NULL,edit_device_id=NULL,edit_instance_id=NULL,edit_expires_at=NULL WHERE workspace_id IN(SELECT workspace_id FROM api_cloud_workspaces WHERE account_id=$1)").bind(source).execute(&mut **tx).await?;
        }
        Ok(())
    }
}
