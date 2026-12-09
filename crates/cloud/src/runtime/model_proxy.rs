//! Enrolled task credentials are purpose-limited and never contain workspace keys.
use super::*;
impl RuntimeControl {
    pub(crate) async fn issue_model_proxy(
        &self,
        id: &str,
        runtime_credential: &str,
        provider: &str,
        connection_owner: &str,
        connection: &str,
        epoch: i64,
        now: i64,
    ) -> Result<(String, String), ApiError> {
        let (access, _) = self
            .scope_access(id, None, true)
            .await?
            .ok_or_else(|| ApiError::forbidden("workspace_model_scope_required"))?;
        let member = access
            .membership
            .as_ref()
            .ok_or_else(|| ApiError::forbidden("workspace_membership_required"))?;
        let row: Value = sqlx::query_scalar(
            "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id=$1",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await?;
        let runtime_hash = hash(runtime_credential);
        if row["runtime_credential_hash"] != runtime_hash
            || blocked(&row)
            || row["desired_state"] != "ready"
            || !enrollment_matches(&row)
            || !storage_enrolled(&row)
        {
            return Err(ApiError::unauthorized("workspace_runtime_fenced"));
        }
        let token=self.signer.model_proxy(json!({"task":id,"owner":access.owner_id,"actor":access.actor.account_id,"membership":member.id,"provider":provider,"connectionOwner":connection_owner,"connection":connection,"epoch":epoch,"runtimeHash":runtime_hash,"generation":row["request_config"]["runtimeGeneration"].as_i64().unwrap_or(1)}),now)?;
        Ok((
            token,
            format!(
                "{}/v1/runtime/models/{provider}",
                self.signer.issuer().trim_end_matches('/')
            ),
        ))
    }
    pub(crate) async fn model_proxy_access(
        &self,
        token: &str,
        now: i64,
    ) -> Result<(crate::access::Access, Value), ApiError> {
        let claims = self.signer.verify_model_proxy(token, now)?;
        let id = required(&claims, "task")?;
        let owner = required(&claims, "owner")?;
        let actor = required(&claims, "actor")?;
        self.invalidate_organization_access(
            owner
                .strip_prefix("organization:")
                .ok_or_else(|| ApiError::forbidden("workspace_scope_required"))?,
            actor,
        )
        .await;
        let writer:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_control_owners WHERE resource_kind='workspace' AND resource_id=$1 AND backend='rust' AND generation=$2)").bind(id).bind(claims["generation"].as_i64().unwrap_or(0)).fetch_one(&self.pool).await?;
        if !writer {
            return Err(ApiError::unauthorized("workspace_runtime_fenced"));
        }

        let (access, _) = self
            .scope_access(id, Some(required(&claims, "actor")?), true)
            .await?
            .ok_or_else(|| ApiError::forbidden("workspace_model_scope_required"))?;
        let row: Value = sqlx::query_scalar(
            "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id=$1",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await?;
        if access.owner_id != claims["owner"]
            || access.membership.as_ref().map(|m| m.id.as_str()) != claims["membership"].as_str()
            || blocked(&row)
            || row["desired_state"] != "ready"
            || row["request_config"]["runtimeGeneration"]
                .as_i64()
                .unwrap_or(1)
                != claims["generation"].as_i64().unwrap_or(0)
            || row["runtime_credential_hash"] != claims["runtimeHash"]
            || row["request_config"]["runtimeCredentialExpiresAtMs"]
                .as_i64()
                .unwrap_or(0)
                <= now
            || !enrollment_matches(&row)
            || !storage_enrolled(&row)
        {
            return Err(ApiError::unauthorized("workspace_runtime_fenced"));
        }
        let provider = required(&claims, "provider")?;
        let chat = crate::access::WorkspaceChat::from_row(&row)?;
        if chat
            .revision()?
            .is_some_and(|policy| policy.has_other_editors())
            && claims["connectionOwner"].as_str() != Some(chat.owner())
        {
            return Err(ApiError::forbidden("model_proxy_connection_changed"));
        }
        let selected =
            super::grants::agents::selected(&row["request_config"], provider, &access.owner_id)?;
        if selected
            .as_ref()
            .map(|binding| (binding.owner_id.as_str(), binding.connection_id.as_str()))
            != Some((
                required(&claims, "connectionOwner")?,
                required(&claims, "connection")?,
            ))
        {
            return Err(ApiError::forbidden("model_proxy_connection_changed"));
        }
        let control = self
            .authority
            .as_ref()
            .ok_or_else(|| ApiError::unavailable("model_proxy_unavailable"))?;
        let (_, epoch) = control
            .delivery_binding(
                required(&claims, "connectionOwner")?,
                required(&claims, "connection")?,
                provider,
            )
            .await?;
        if Some(epoch) != claims["epoch"].as_i64() {
            return Err(ApiError::forbidden("model_proxy_connection_changed"));
        }
        Ok((access, claims))
    }
}
