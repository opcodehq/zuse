//! Recheck the author of a failed turn before its runtime retries it.
use super::*;
use crate::access::{ChatOperation, WorkspaceChat};

impl RuntimeControl {
    pub(crate) async fn authorize_usage_resume(
        &self,
        id: &str,
        credential: &str,
        session: &str,
        message: &str,
        now: i64,
    ) -> Result<(), ApiError> {
        if !validation::id(session) || !validation::id(message) {
            return Err(ApiError::bad_request("invalid_usage_resume_source"));
        }
        let refusal = || ApiError::forbidden("usage_resume_sender_access_changed");
        let row: Value = sqlx::query_scalar(
            "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id=$1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(refusal)?;
        super::super::mailbox::runtime_auth(&row, credential, now)?;
        let chat = WorkspaceChat::from_row(&row)?;
        let org = chat.scope().organization_id().ok_or_else(refusal)?;
        let policy = chat.revision()?.ok_or_else(refusal)?;
        let (sender, membership): (String, Option<String>) = sqlx::query_as(
            "SELECT coalesce(q.actor_id,a.actor_id),coalesce(q.actor->>'membershipId',a.acceptance->>'senderMembershipId')
             FROM zuse_rust_task_command_execution e
             LEFT JOIN zuse_rust_task_command_actions a USING(workspace_id,session_id,command_id)
             LEFT JOIN zuse_rust_task_command_queue q ON q.workspace_id=e.workspace_id AND q.session_id=e.session_id
                AND q.claimed_command_id=e.command_id
             WHERE e.workspace_id=$1 AND e.session_id=$2 AND e.message_id=$3
               AND e.state IN ('running','failed') AND coalesce(q.actor_id,a.actor_id) IS NOT NULL",
        ).bind(id).bind(session).bind(message).fetch_optional(&self.pool).await?.ok_or_else(refusal)?;
        let membership = membership
            .as_deref()
            .or_else(|| (sender == policy.creator_subject()).then(|| policy.creator_membership()))
            .ok_or_else(refusal)?;
        self.invalidate_organization_access(org, &sender).await;
        let access = self.scope_actor(chat.owner(), &sender).await?;
        if access.membership.as_ref().map(|member| member.id.as_str()) != Some(membership) {
            return Err(refusal());
        }
        let mut tx = self.pool.begin().await?;
        let (current, _, _) = locked_workspace(&mut tx, id).await?;
        super::super::mailbox::runtime_auth(&current, credential, now)?;
        WorkspaceChat::from_row(&current)?.authorize_at(
            &access,
            ChatOperation::Write,
            Some(&policy),
        )?;
        crate::billing::require_member_capacity(
            &mut tx,
            &access.owner_id,
            crate::billing::turn_member(&current, Some(membership)),
            now,
        )
        .await?;
        tx.commit().await?;
        Ok(())
    }
}
