//! Durable attempt identity and monotonic progress, shared by runtime and CLI updates.
use super::*;
use zuse_protocol::cloud_runtime_updates::{ProgressPhase, UpdateProgress};

pub(super) async fn failure(
    tx: &mut Transaction<'_, Postgres>,
    id: &str,
    component: &str,
    attempt: Option<&str>,
    code: &str,
    now: i64,
) -> Result<Option<String>, ApiError> {
    let Some(attempt) = attempt else {
        return Ok(None);
    };
    let sha: Option<String> = sqlx::query_scalar("UPDATE zuse_rust_update_attempts SET failure_counted=true,state='failed',error_code=$4 WHERE workspace_id=$1 AND component=$2 AND update_id=$3 AND NOT failure_counted RETURNING target_sha256")
        .bind(id).bind(component).bind(attempt).bind(code).fetch_optional(&mut **tx).await?;
    if let Some(sha) = &sha {
        let table = if component == "runtime" {
            "zuse_rust_runtime_update_failures"
        } else {
            "zuse_rust_harness_update_failures"
        };
        sqlx::query(&format!("INSERT INTO {table}(workspace_id,sha256,failures,error_code,updated_at) VALUES($1,$2,1,$3,$4) ON CONFLICT(workspace_id,sha256) DO UPDATE SET failures={table}.failures+1,error_code=EXCLUDED.error_code,updated_at=EXCLUDED.updated_at"))
            .bind(id).bind(sha).bind(code).bind(now).execute(&mut **tx).await?;
        // A superseded attempt may report late, after another retry was
        // offered. Cancel that offer as soon as the real failure budget is spent.
        let (offers, slot) = if component == "runtime" {
            ("zuse_rust_runtime_updates", "")
        } else {
            ("zuse_rust_harness_updates", " AND agent=$4")
        };
        let query = format!(
            "UPDATE {offers} SET state='failed',error_code='update_retries_exhausted',updated_at=$3 WHERE workspace_id=$1 AND target_sha256=$2 AND state IN ('pending','downloading','offered') AND EXISTS(SELECT 1 FROM {table} WHERE workspace_id=$1 AND sha256=$2 AND failures>=2){slot}"
        );
        let q = sqlx::query(&query).bind(id).bind(sha).bind(now);
        if component == "runtime" {
            q.execute(&mut **tx).await?;
        } else {
            q.bind(component).execute(&mut **tx).await?;
        }
    }
    Ok(sha)
}

pub(super) async fn outcome(
    tx: &mut Transaction<'_, Postgres>,
    id: &str,
    component: &str,
    attempt: Option<&str>,
    state: &str,
) -> Result<(), ApiError> {
    sqlx::query("UPDATE zuse_rust_update_attempts SET state=$4 WHERE workspace_id=$1 AND component=$2 AND update_id=$3")
        .bind(id).bind(component).bind(attempt).bind(state).execute(&mut **tx).await?;
    Ok(())
}

impl RuntimeControl {
    pub async fn update_progress(
        &self,
        id: &str,
        credential: &str,
        progress: Vec<UpdateProgress>,
        now: i64,
    ) -> Result<Value, ApiError> {
        self.runtime_scope_access(id, credential, now).await?;
        if progress.len() > 4 || progress.iter().any(|p| !p.valid()) {
            return Err(ApiError::bad_request("invalid_update_progress"));
        }
        let mut tx = self.pool.begin().await?;
        for p in progress {
            let phase = match p.phase {
                ProgressPhase::Downloading => 0,
                ProgressPhase::Staged => 1,
                ProgressPhase::Swapped => 2,
            };
            // Duplicates, URL refreshes, and regressions do not buy more time.
            sqlx::query("UPDATE zuse_rust_update_attempts SET bytes_downloaded=GREATEST(bytes_downloaded,$4),phase=GREATEST(phase,$5),progress_at=$6,deadline_at=$7 WHERE workspace_id=$1 AND component=$2 AND update_id=$3 AND state='in-flight' AND deadline_at>$6 AND (bytes_downloaded<$4 OR phase<$5)")
                .bind(id).bind(p.component).bind(p.update_id).bind(p.bytes_downloaded as i64).bind(phase).bind(now).bind(now+runtime_updates::IN_FLIGHT_DEADLINE_MS).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(json!({"recorded":true}))
    }
}

impl RuntimeControl {
    pub async fn begin_update_swap(
        &self,
        id: &str,
        credential: &str,
        component: &str,
        now: i64,
    ) -> Result<Option<zuse_protocol::cloud_runtime_updates::SwapLease>, ApiError> {
        if !matches!(component, "runtime" | "harness") {
            return Err(ApiError::bad_request("invalid_swap_component"));
        }
        self.runtime_scope_access(id, credential, now).await?;
        let mut tx = self.pool.begin().await?;
        let (row, _, _) = locked_workspace_with(&mut tx, id, WorkspaceLock::Command).await?;
        mailbox::runtime_auth(&row, credential, now)?;
        if blocked(&row) || row["desired_state"] != "ready" {
            return Ok(None);
        }
        // Explicitly deferred CLI messages are not runnable on the current CLI.
        // They remain durable and fenced until adoption. Every other queued or
        // leased command, turn, or pending send excludes the swap.
        let busy:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_mailbox_commands c LEFT JOIN zuse_rust_task_command_execution e USING(workspace_id,command_id) WHERE c.workspace_id=$1 AND c.state NOT IN ('applied','rejected','expired','cancelled','outcome-unknown') AND NOT (NOT c.ever_leased AND COALESCE(e.error_code=$2,false))) OR EXISTS(SELECT 1 FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND state IN ('starting','running','waiting-input')) OR EXISTS(SELECT 1 FROM zuse_rust_task_command_queue q LEFT JOIN zuse_rust_task_command_drains d USING(workspace_id,session_id) WHERE q.workspace_id=$1 AND q.state='queued' AND NOT COALESCE(d.last_error=$2,false))")
            .bind(id).bind(if component=="harness" {zuse_protocol::cloud_runtime_updates::CODEX_UPDATING} else {zuse_protocol::cloud_runtime_updates::RUNTIME_UPDATING}).fetch_one(&mut *tx).await?;
        if busy {
            return Ok(None);
        }
        let token = uuid::Uuid::new_v4().to_string();
        let expires_at = now + 5_000;
        let held=sqlx::query("INSERT INTO zuse_rust_update_swaps(workspace_id,token,expires_at) VALUES($1,$2,$3) ON CONFLICT(workspace_id) DO UPDATE SET token=EXCLUDED.token,expires_at=EXCLUDED.expires_at WHERE zuse_rust_update_swaps.expires_at<=$4")
            .bind(id).bind(&token).bind(expires_at).bind(now).execute(&mut *tx).await?.rows_affected();
        tx.commit().await?;
        Ok((held == 1)
            .then_some(zuse_protocol::cloud_runtime_updates::SwapLease { token, expires_at }))
    }
    pub async fn end_update_swap(
        &self,
        id: &str,
        credential: &str,
        token: &str,
        now: i64,
    ) -> Result<Value, ApiError> {
        self.runtime_scope_access(id, credential, now).await?;
        sqlx::query("DELETE FROM zuse_rust_update_swaps WHERE workspace_id=$1 AND token=$2")
            .bind(id)
            .bind(token)
            .execute(&self.pool)
            .await?;
        Ok(json!({"released":true}))
    }
}

/// A delayed packet cannot undo a newer installed/committed runtime or CLI.
pub(super) async fn may_pin(
    tx: &mut Transaction<'_, Postgres>,
    id: &str,
    component: &str,
    attempt: Option<&str>,
    sha: &str,
) -> Result<bool, ApiError> {
    let Some(attempt) = attempt else {
        return Ok(true);
    };
    Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_update_attempts a WHERE a.workspace_id=$1 AND a.component=$2 AND a.update_id=$3 AND a.target_sha256=$4 AND NOT a.failure_counted AND NOT EXISTS(SELECT 1 FROM zuse_rust_update_attempts newer WHERE newer.workspace_id=a.workspace_id AND newer.component=a.component AND newer.created_at>a.created_at AND NOT newer.failure_counted AND (newer.phase>=2 OR newer.state IN ('committed','adopted'))))")
        .bind(id).bind(component).bind(attempt).bind(sha).fetch_one(&mut **tx).await?)
}
