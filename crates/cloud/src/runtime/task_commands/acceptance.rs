//! How the guest acceptance tests get a computer the server takes messages
//! for. They write the computer's row themselves, to run a real runtime
//! against it; this writes what creation writes beside that row.
use super::*;

impl RuntimeControl {
    /// Seal the policy and session of the personal computer `workspace_id`
    /// and accept its first message, as creation does for a new one.
    /// `intent` is the launch as creation sees it (with `firstMessage`);
    /// `release` lists the agents the computer has installed.
    pub async fn admit_acceptance_computer(
        &self,
        workspace_id: &str,
        intent: &Value,
        release: &Value,
        now: i64,
    ) -> Result<(), ApiError> {
        let mut tx = self.pool.begin().await?;
        let row: Value = sqlx::query_scalar(
            "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id=$1 FOR UPDATE",
        )
        .bind(workspace_id)
        .fetch_one(&mut *tx)
        .await?;
        let owner = required(&row, "account_id")?;
        let access = Access {
            actor: crate::auth::Principal {
                account_id: owner.into(),
            },
            scope: crate::access::Scope::Personal,
            owner_id: owner.into(),
            membership: None,
        };
        let prepared = serde_json::to_value(
            self.prepare_initial_task_command(&row, &access, intent, release)?,
        )
        .map_err(|_| error("cloud_task_policy_invalid"))?;
        sqlx::query("INSERT INTO zuse_rust_task_command_policies(workspace_id,owner_id,policy_revision,ciphertext,created_at,updated_at) VALUES($1,$2,1,$3,$4,$4)")
            .bind(workspace_id).bind(owner).bind(prepared["policyCiphertext"].as_str()).bind(now).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO zuse_rust_task_command_sessions(workspace_id,session_id,thread_id,state,metadata_ciphertext,created_at) VALUES($1,$2,$3,'active',$4,$5)")
            .bind(workspace_id).bind(required(&row, "initial_session_id")?).bind(required(&row, "chat_id")?).bind(prepared["sessionCiphertext"].as_str()).bind(now).execute(&mut *tx).await?;
        self.accept_launch_tx(&mut tx, &row, &access, intent, Origin::Launch, None, now)
            .await?;
        tx.commit().await?;
        Ok(())
    }
}
