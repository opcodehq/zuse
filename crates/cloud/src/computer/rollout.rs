//! Brings every computer under the controller.
use super::*;

impl Controller {
    /// Takes over the computers that are not run by the controller yet: new
    /// ones, and those the older code ran before. Makes the ones whose
    /// workspace changed due.
    pub async fn apply_rollout(&self, now: Millis) -> Result<u64, ApiError> {
        let mut tx = self.pool.begin().await?;
        // The workspace row is locked first, as everywhere. One that is busy
        // changes in the next round.
        let wanted: Vec<(String, i64)> = sqlx::query_as("SELECT w.workspace_id,COALESCE((w.request_config->>'runtimeGeneration')::bigint,1) FROM api_cloud_workspaces w LEFT JOIN zuse_rust_computers c USING(workspace_id) WHERE w.state<>'deleted' AND (c.mode IS DISTINCT FROM 'controller' OR w.request_config->'rustComputerController' IS NULL) ORDER BY w.workspace_id LIMIT 200 FOR UPDATE OF w SKIP LOCKED")
            .fetch_all(&mut *tx).await?;
        for (id, generation) in &wanted {
            // The marker and the mode change together: from this commit on
            // only the controller starts work here. A job another worker
            // still holds is finished under its own lease first.
            sqlx::query("UPDATE api_cloud_workspaces SET request_config=jsonb_set(request_config,ARRAY[$2],'true'),revision=revision+1 WHERE workspace_id=$1")
                .bind(id).bind(MARKER).execute(&mut *tx).await?;
            sqlx::query("INSERT INTO zuse_rust_computers AS c(workspace_id,generation,mode,desired_presence,desired_reason,due_at,created_at,updated_at) VALUES($1,$2,'controller','asleep','rollout',$3,$3,$3) ON CONFLICT(workspace_id) DO UPDATE SET mode='controller',due_at=excluded.due_at,observed='{}'::jsonb,step=NULL,failure=NULL,epoch=c.epoch+1,lease_token=NULL,lease_expires_at=NULL,updated_at=GREATEST(c.updated_at+1,excluded.updated_at)")
                .bind(id).bind(generation).bind(now).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        sqlx::query("UPDATE zuse_rust_computers c SET due_at=LEAST(c.due_at,$1) FROM api_cloud_workspaces w WHERE w.workspace_id=c.workspace_id AND c.due_at>$1 AND c.source_revision IS DISTINCT FROM w.revision")
            .bind(now).execute(&self.pool).await?;
        Ok(wanted.len() as u64)
    }

    /// Drops what is older than its keeping time.
    pub async fn forget_old(&self, now: Millis) -> Result<(), ApiError> {
        const KEEP: Millis = 30 * 24 * 60 * 60 * 1000;
        sqlx::query("DELETE FROM zuse_rust_computer_steps WHERE finished_at<$1")
            .bind(now - KEEP)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}
