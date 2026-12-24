//! Durable attempt identity and monotonic progress, shared by runtime and CLI updates.
use super::*;
use zuse_protocol::cloud_runtime_updates::{ProgressPhase, UpdateProgress};

/// A runtime swap restarts the runtime in place: a starting or running turn
/// would be lost. A turn waiting for the user's answer is the computer's to
/// judge: it carries a question across the swap (the answer resumes the turn
/// under the same command), and refuses the swap itself for a wait it cannot
/// carry. Runtimes from before carrying never ask while a turn waits
/// (2026-12-21: an Intern question held a staged update until the supervisor
/// was restarted by hand).
const SWAP_BUSY_SQL: &str = "SELECT EXISTS(SELECT 1 FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND ever_leased AND state NOT IN ('applied','rejected','expired','cancelled','outcome-unknown')) OR EXISTS(SELECT 1 FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND state IN ('starting','running'))";
/// A CLI adoption only changes which bundle new turns start from; running
/// and waiting turns keep their own. The computer checks per agent that no
/// turn of the adopted agent is working; the server only excludes claimed
/// commands and a turn still starting (its agent may be resolving its CLI).
const HARNESS_SWAP_BUSY_SQL: &str = "SELECT EXISTS(SELECT 1 FROM zuse_rust_mailbox_commands WHERE workspace_id=$1 AND ever_leased AND state NOT IN ('applied','rejected','expired','cancelled','outcome-unknown')) OR EXISTS(SELECT 1 FROM zuse_rust_task_command_execution WHERE workspace_id=$1 AND state='starting')";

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
    pub async fn report_launcher_verification(
        &self,
        id: &str,
        credential: &str,
        verified: bool,
        now: i64,
    ) -> Result<(), ApiError> {
        self.runtime_scope_access(id, credential, now).await?;
        Self::launcher_verification_on(&mut *self.pool.acquire().await?, id, verified, now).await?;
        Ok(())
    }
    /// Record whether the computer's launcher verified the runtime at boot.
    /// Writes only when that changes, and answers the row as written then.
    /// A launcher that is not verified is due for its repair from now on
    /// ([`runtime_updates::launcher::repairing`]), unless the repair already
    /// gave up on this machine.
    pub(super) async fn launcher_verification_on(
        conn: &mut sqlx::PgConnection,
        id: &str,
        verified: bool,
        now: i64,
    ) -> Result<Option<Value>, ApiError> {
        sqlx::query_scalar("UPDATE api_cloud_workspaces SET request_config=(CASE WHEN $2 THEN request_config ELSE request_config-'rustVerifiedRuntimeGate' END)||jsonb_build_object('rustRuntimeGateBootVerified',$2::boolean)||CASE WHEN NOT $2 AND request_config->>'rustRuntimeGateStatus'='verified' THEN jsonb_build_object('rustRuntimeGateStatus','unconfirmed','rustRuntimeGateError','launcher_verification_missing') ELSE '{}'::jsonb END||CASE WHEN NOT $2 AND (request_config->'rustRuntimeGateNeedsRecreation') IS DISTINCT FROM 'true'::jsonb THEN jsonb_build_object('rustRuntimeGateRetryAfter',$3::bigint) ELSE '{}'::jsonb END WHERE workspace_id=$1 AND ((request_config->'rustRuntimeGateBootVerified') IS DISTINCT FROM to_jsonb($2::boolean) OR (NOT $2 AND request_config ? 'rustVerifiedRuntimeGate')) RETURNING to_jsonb(api_cloud_workspaces)")
            .bind(id).bind(verified).bind(now).fetch_optional(conn).await.map_err(super::lock_busy)
    }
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
        // Only work already claimed by this computer excludes a swap.
        // Unleased messages (including followers, paused queues and review
        // holds) remain durable on the server and are claimed after the fence.
        let busy: bool = sqlx::query_scalar(if component == "runtime" {
            SWAP_BUSY_SQL
        } else {
            HARNESS_SWAP_BUSY_SQL
        })
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        if busy {
            return Ok(None);
        }
        let token = uuid::Uuid::new_v4().to_string();
        let expires_at = now + zuse_protocol::cloud_runtime_updates::SWAP_LEASE_MS;
        let held=sqlx::query("INSERT INTO zuse_rust_update_swaps(workspace_id,token,expires_at) VALUES($1,$2,$3) ON CONFLICT(workspace_id) DO UPDATE SET token=EXCLUDED.token,expires_at=EXCLUDED.expires_at WHERE zuse_rust_update_swaps.expires_at<=$4")
            .bind(id).bind(&token).bind(expires_at).bind(now).execute(&mut *tx).await?.rows_affected();
        let order = if component == "runtime" && held == 1 {
            Self::standing_order(&mut tx, id, &row).await?
        } else {
            None
        };
        tx.commit().await?;
        Ok(
            (held == 1).then_some(zuse_protocol::cloud_runtime_updates::SwapLease {
                token,
                expires_at,
                order,
            }),
        )
    }
    /// What the supervisor is to do about the swap this lease is for. Only on
    /// a computer the controller runs; any other keeps the runtime's own
    /// rollback, as does one whose versions are not known.
    pub(super) async fn standing_order(
        tx: &mut Transaction<'_, Postgres>,
        id: &str,
        row: &Value,
    ) -> Result<Option<zuse_protocol::computer_control::CommandFrame>, ApiError> {
        use zuse_protocol::computer_control as control;
        if !crate::computer::controlled(row) {
            return Ok(None);
        }
        let update: Option<(String, String, i64)> = sqlx::query_as("SELECT u.update_id,u.target_sha256,c.epoch FROM zuse_rust_runtime_updates u JOIN zuse_rust_computers c USING (workspace_id) WHERE u.workspace_id=$1 AND c.mode='controller'")
            .bind(id).fetch_optional(&mut **tx).await?;
        let config = &row["request_config"];
        let previous = config["runtimeRelease"]["sha256"]
            .as_str()
            .or_else(|| config["initialRuntimeBootstrap"]["runtimeSha256"].as_str());
        let (Some((update, to, epoch)), Some(previous), Some(generation)) =
            (update, previous, config["runtimeGeneration"].as_u64())
        else {
            return Ok(None);
        };
        let frame = control::CommandFrame {
            version: control::VERSION,
            generation,
            epoch: epoch.max(1) as u64,
            step_id: update,
            command: control::Command::Swap {
                to,
                order: crate::computer::standing_order(previous.to_owned()),
            },
        };
        // The computer reads it as strictly; one it would refuse is not sent.
        Ok(serde_json::to_value(&frame)
            .ok()
            .and_then(|frame| control::parse_command(&frame).ok()))
    }
    pub(super) async fn hint_update_mailbox_tx(
        tx: &mut Transaction<'_, Postgres>,
        id: &str,
    ) -> Result<(), ApiError> {
        sqlx::query("UPDATE zuse_rust_mailboxes SET revision=revision+1 WHERE workspace_id=$1")
            .bind(id)
            .execute(&mut **tx)
            .await?;
        Ok(())
    }
    pub async fn end_update_swap(
        &self,
        id: &str,
        credential: &str,
        token: &str,
        now: i64,
    ) -> Result<Value, ApiError> {
        self.runtime_scope_access(id, credential, now).await?;
        let mut tx = self.pool.begin().await?;
        let (row, _, _) = locked_workspace_with(&mut tx, id, WorkspaceLock::Command).await?;
        mailbox::runtime_auth(&row, credential, now)?;
        let released =
            sqlx::query("DELETE FROM zuse_rust_update_swaps WHERE workspace_id=$1 AND token=$2")
                .bind(id)
                .bind(token)
                .execute(&mut *tx)
                .await?
                .rows_affected()
                > 0;
        if released {
            Self::hint_update_mailbox_tx(&mut tx, id).await?;
        }
        tx.commit().await?;
        if released {
            let _ = self.mailbox_changes.send(Arc::from(id));
        }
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

#[cfg(test)]
mod review_tests {
    use super::*;
    #[tokio::test]
    #[ignore = "requires explicit isolated localhost PostgreSQL"]
    async fn review_swap_busy_ignores_update_followers_paused_and_review_queues() {
        let pool = PgPool::connect(&std::env::var("ZUSE_CLOUD_TEST_DATABASE_URL").unwrap())
            .await
            .unwrap();
        let mut tx = pool.begin().await.unwrap();
        sqlx::raw_sql("CREATE TEMP TABLE zuse_rust_mailbox_commands(workspace_id text,command_id text,state text,ever_leased boolean) ON COMMIT DROP; CREATE TEMP TABLE zuse_rust_task_command_execution(workspace_id text,command_id text,state text,error_code text) ON COMMIT DROP; CREATE TEMP TABLE zuse_rust_task_command_queue(workspace_id text,state text,paused boolean,review_required boolean) ON COMMIT DROP;").execute(&mut *tx).await.unwrap();
        // Separate statements also exercise the same conditions with no queued
        // error on followers, which was the deadlock before this change.
        sqlx::raw_sql("INSERT INTO zuse_rust_mailbox_commands VALUES('w','first','accepted',false),('w','second','accepted',false); INSERT INTO zuse_rust_task_command_execution VALUES('w','first','queued',NULL),('w','second','queued',NULL); INSERT INTO zuse_rust_task_command_queue VALUES('w','queued',true,false),('w','queued',false,true);").execute(&mut *tx).await.unwrap();
        for code in [
            zuse_protocol::cloud_runtime_updates::CODEX_UPDATING,
            zuse_protocol::cloud_runtime_updates::CODEX_UPDATE_REQUIRED,
            zuse_protocol::cloud_runtime_updates::RUNTIME_UPDATE_UNAVAILABLE,
            zuse_protocol::cloud_runtime_updates::RUNTIME_UPDATING,
        ] {
            sqlx::query("UPDATE zuse_rust_task_command_execution SET error_code=$1 WHERE command_id='first'").bind(code).execute(&mut *tx).await.unwrap();
            assert!(
                !sqlx::query_scalar::<_, bool>(SWAP_BUSY_SQL)
                    .bind("w")
                    .fetch_one(&mut *tx)
                    .await
                    .unwrap(),
                "{code}"
            );
        }
        sqlx::query("UPDATE zuse_rust_mailbox_commands SET ever_leased=true,state='leased' WHERE command_id='first'").execute(&mut *tx).await.unwrap();
        assert!(
            sqlx::query_scalar::<_, bool>(SWAP_BUSY_SQL)
                .bind("w")
                .fetch_one(&mut *tx)
                .await
                .unwrap()
        );
        sqlx::query(
            "UPDATE zuse_rust_mailbox_commands SET state='applied' WHERE command_id='first'",
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        assert!(
            !sqlx::query_scalar::<_, bool>(SWAP_BUSY_SQL)
                .bind("w")
                .fetch_one(&mut *tx)
                .await
                .unwrap(),
            "an acknowledged but parked local queue is not executing"
        );
        // A runtime swap restarts in place: a working turn holds it. A turn
        // waiting for the user's answer does not: the computer carries its
        // question or refuses the swap itself. A CLI adoption leaves every
        // turn its bundle; only a starting turn holds it on the server (the
        // computer checks per agent that the adopted agent is not working).
        for (state, runtime, harness) in [
            ("starting", true, true),
            ("running", true, false),
            ("waiting-input", false, false),
        ] {
            sqlx::query(
                "UPDATE zuse_rust_task_command_execution SET state=$1 WHERE command_id='first'",
            )
            .bind(state)
            .execute(&mut *tx)
            .await
            .unwrap();
            for (sql, busy, component) in [
                (SWAP_BUSY_SQL, runtime, "runtime"),
                (HARNESS_SWAP_BUSY_SQL, harness, "harness"),
            ] {
                assert_eq!(
                    sqlx::query_scalar::<_, bool>(sql)
                        .bind("w")
                        .fetch_one(&mut *tx)
                        .await
                        .unwrap(),
                    busy,
                    "{component} swap with a {state} turn"
                );
            }
        }
        sqlx::query(
            "UPDATE zuse_rust_task_command_execution SET state='running' WHERE command_id='first'",
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query("UPDATE zuse_rust_task_command_execution SET state='outcome-unknown' WHERE command_id='first'").execute(&mut *tx).await.unwrap();
        assert!(
            !sqlx::query_scalar::<_, bool>(SWAP_BUSY_SQL)
                .bind("w")
                .fetch_one(&mut *tx)
                .await
                .unwrap()
        );
        tx.rollback().await.unwrap();
        pool.close().await;
    }
}
