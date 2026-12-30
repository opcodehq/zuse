//! An Intern's finished thread gives its computer back.
//!
//! ```text
//! asleep, nothing left to do ─ REST_MS ─▶ archived by the server
//!                                         ─▶ backed up, computer deleted (`recovery`)
//! its Intern's next message  ───────────▶ unarchived, restored from the backup
//! ```
//!
//! The provider allows so many computers for all of us, asleep or not, and an
//! Intern starts a new thread for every piece of work. The chat stays, readable
//! and archived; a person can unarchive it like any other. Archiving is the
//! ordinary lifecycle action, so its backup, deletion and restore are the ones
//! every archived chat has.
use super::*;
use crate::{access::Scope, auth::Principal};

/// How long a finished thread's computer sleeps before it is given back
/// (owner's rule, 2026-12-30: two days after it finished working).
const REST_MS: i64 = 2 * 24 * 60 * 60 * 1000;
/// Archived in one pass; the next pass goes on. Each backup wakes a computer.
const BATCH: i64 = 5;
/// The lifecycle commands of this module. A thread whose archive has one was
/// not archived by a person or its Intern.
const COMMAND: &str = "finished-thread:";
pub(super) const IN_USE: &str = "cloud_thread_in_use";

const THREADS_PRESENT: &str = "SELECT to_regclass('zuse_rust_zapper_threads') IS NOT NULL AND to_regclass('zuse_rust_zapper_thread_reports') IS NOT NULL AND to_regclass('zuse_rust_task_command_queue') IS NOT NULL AND to_regclass('zuse_rust_automation_registrations') IS NOT NULL";

/// Computer `w` ran an Intern's thread, has slept since `$1` or longer, and
/// nothing is left to do on it: no message waits, no turn runs or waits for an
/// answer, its Intern was told of every one, and no automation starts there.
/// Anything that woke it, a person's look included, ended with a later sleep.
const FINISHED: &str = "w.state='paused' AND w.desired_state='paused' AND w.provider_sandbox_id IS NOT NULL AND EXISTS(SELECT 1 FROM zuse_rust_zapper_threads t WHERE t.child_workspace=w.workspace_id) AND (SELECT max(o.updated_at) FROM zuse_rust_lifecycle_operations o WHERE o.workspace_id=w.workspace_id)<=$1 AND NOT EXISTS(SELECT 1 FROM zuse_rust_zapper_thread_reports r WHERE r.child_workspace=w.workspace_id) AND NOT EXISTS(SELECT 1 FROM zuse_rust_task_command_queue q WHERE q.workspace_id=w.workspace_id AND q.state='queued') AND NOT EXISTS(SELECT 1 FROM zuse_rust_task_command_execution e WHERE e.workspace_id=w.workspace_id AND e.state NOT IN ('completed','cancelled','failed','outcome-unknown')) AND NOT EXISTS(SELECT 1 FROM zuse_rust_automation_registrations a WHERE a.workspace_id=w.workspace_id AND a.enabled)";

/// Asked again under the workspace lock of the archive.
pub(super) async fn finished_tx(
    tx: &mut Transaction<'_, Postgres>,
    id: &str,
    now: i64,
) -> Result<bool, ApiError> {
    Ok(sqlx::query_scalar(&format!(
        "SELECT EXISTS(SELECT 1 FROM api_cloud_workspaces w WHERE w.workspace_id=$2 AND {FINISHED})"
    ))
    .bind(now - REST_MS)
    .bind(id)
    .fetch_one(&mut **tx)
    .await?)
}

/// The server acts for the chat's owner; nobody's access is used.
fn as_owner(owner: &str) -> Result<Access, ApiError> {
    Ok(Access {
        actor: Principal {
            account_id: owner.to_owned(),
        },
        scope: Scope::from_owner(owner)?,
        owner_id: owner.to_owned(),
        membership: None,
    })
}

impl RuntimeControl {
    /// Archives the threads that have rested long enough and says how many.
    /// One that can't be archived is logged and never holds up the others.
    pub(in crate::runtime) async fn archive_finished_threads(
        &self,
        now: i64,
    ) -> Result<usize, ApiError> {
        if !crate::db::schema::present(&self.pool, THREADS_PRESENT).await? {
            return Ok(0);
        }
        // In no order, so a few that can't be archived don't take every pass.
        let finished: Vec<(String, String)> = sqlx::query_as(&format!("SELECT w.workspace_id,w.account_id FROM api_cloud_workspaces w WHERE {FINISHED} ORDER BY random() LIMIT $2"))
            .bind(now - REST_MS)
            .bind(BATCH)
            .fetch_all(&self.pool)
            .await?;
        let mut archived = 0;
        for (id, owner) in finished {
            let command = format!("{COMMAND}{}", uuid::Uuid::new_v4());
            let result = self
                .lifecycle_action_with_retry(
                    &id,
                    &as_owner(&owner)?,
                    Action::Archive,
                    Some(&command),
                    now,
                    By::Server,
                )
                .await;
            match result {
                Ok(_) => {
                    tracing::info!(workspace = %id, event = "finished_thread_archived", "Finished Intern thread gives its computer back");
                    archived += 1;
                }
                Err(error) if error.code == IN_USE => {}
                Err(error) => {
                    tracing::warn!(workspace = %id, code = error.code, "Finished Intern thread kept its computer");
                }
            }
        }
        Ok(archived)
    }

    /// Whether the archive of `row` is this module's.
    pub(in crate::runtime) async fn archived_as_finished(
        &self,
        row: &Value,
    ) -> Result<bool, ApiError> {
        if row["state"] != "archived" || row["desired_state"] != "archived" {
            return Ok(false);
        }
        Ok(sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_lifecycle_operations WHERE operation_id=$1 AND workspace_id=$2 AND action='archive' AND starts_with(command_id,$3))")
            .bind(row["request_config"]["rustLifecycleOperation"]["id"].as_str())
            .bind(required(row, "workspace_id")?)
            .bind(COMMAND)
            .fetch_one(&self.pool)
            .await?)
    }

    /// Unarchives `row` for `message` of its Intern, whose access to the
    /// thread the caller has checked. The message then wakes or restores its
    /// computer like any other.
    pub(in crate::runtime) async fn bring_back_finished_thread(
        &self,
        row: &Value,
        message: &str,
        now: i64,
    ) -> Result<(), ApiError> {
        let command = format!("{COMMAND}back:{}", hash(message));
        self.lifecycle_action_with_retry(
            required(row, "workspace_id")?,
            &as_owner(required(row, "account_id")?)?,
            Action::Unarchive,
            Some(&command),
            now,
            By::Server,
        )
        .await?;
        Ok(())
    }
}
