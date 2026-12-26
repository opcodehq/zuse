//! Scoped model connections. Personal-first ordering never transfers a provider
//! credential to an independently configured gateway.
use super::*;
#[derive(Clone)]
pub(crate) struct ProxyBinding {
    pub owner: String,
    pub id: String,
    pub agent: String,
    pub epoch: i64,
    pub endpoint: Option<String>,
    pub protocol: Option<String>,
}
impl ConnectionControl {
    pub(crate) async fn proxy_bindings(
        &self,
        actor: &str,
        workspace: &str,
    ) -> Result<Vec<ProxyBinding>, ApiError> {
        let policy = crate::routes::workspace_model_controls::policy(
            &self.pool,
            workspace
                .strip_prefix("organization:")
                .ok_or_else(|| ApiError::bad_request("workspace_scope_required"))?,
        )
        .await?;
        // A member's own keys (their legacy personal rows, or their member
        // connections in this workspace) count as personal keys. Another
        // member's own keys are never used.
        let personal_allowed = policy["allowPersonalKeys"] != false;
        let owners: Vec<&str> = [actor, workspace]
            .into_iter()
            .filter(|owner| {
                self.accounts.contains(*owner) && (owner == &workspace || personal_allowed)
            })
            .collect();
        let preferences: bool = crate::db::schema::present(
            &self.pool,
            "SELECT to_regclass('zuse_workspace_model_connection_preferences') IS NOT NULL",
        )
        .await?;
        let rows: Vec<(String, String, String, Option<String>, Option<String>, i64)> =
            if preferences {
                sqlx::query_as("SELECT c.owner_id,c.connection_id,c.agent,p.endpoint,p.protocol,c.authority_epoch FROM cloud_agent_connections c LEFT JOIN zuse_workspace_model_connection_preferences p ON p.owner_id=c.owner_id AND p.connection_id=c.connection_id WHERE c.owner_id=ANY($1) AND (c.member_id IS NULL OR c.member_id=$3) AND ($4 OR c.member_id IS NULL) AND c.method='api-key' AND c.state='connected' AND c.credential_ciphertext IS NOT NULL AND (c.expires_at IS NULL OR c.expires_at>$2) ORDER BY (c.member_id IS NOT NULL) DESC,coalesce(p.priority,0),c.created_at,c.connection_id").bind(&owners).bind(chrono::Utc::now().timestamp_millis()).bind(actor).bind(personal_allowed).fetch_all(&self.pool).await?
            } else {
                sqlx::query_as("SELECT owner_id,connection_id,agent,NULL::text,NULL::text,authority_epoch FROM cloud_agent_connections WHERE owner_id=ANY($1) AND (member_id IS NULL OR member_id=$3) AND ($4 OR member_id IS NULL) AND method='api-key' AND state='connected' AND credential_ciphertext IS NOT NULL AND (expires_at IS NULL OR expires_at>$2) ORDER BY (member_id IS NOT NULL) DESC,created_at,connection_id").bind(&owners).bind(chrono::Utc::now().timestamp_millis()).bind(actor).bind(personal_allowed).fetch_all(&self.pool).await?
            };
        Ok(rows
            .into_iter()
            .map(
                |(owner, id, agent, endpoint, protocol, epoch)| ProxyBinding {
                    owner,
                    id,
                    agent,
                    endpoint,
                    protocol,
                    epoch,
                },
            )
            .collect())
    }
    pub(crate) async fn resolve_bound_proxy(
        &self,
        access: &crate::access::Access,
        claims: &Value,
    ) -> Result<ProxyBinding, ApiError> {
        self.proxy_bindings(&access.actor.account_id, &access.owner_id)
            .await?
            .into_iter()
            .find(|binding| {
                Some(binding.id.as_str()) == claims["connection"].as_str()
                    && Some(binding.owner.as_str()) == claims["connectionOwner"].as_str()
                    && Some(binding.agent.as_str()) == claims["provider"].as_str()
                    && Some(binding.epoch) == claims["epoch"].as_i64()
            })
            .ok_or_else(|| ApiError::forbidden("model_proxy_connection_changed"))
    }

    pub(crate) async fn resolve_proxy(
        &self,
        actor: &str,
        workspace: &str,
        provider: &str,
        model: &str,
    ) -> Result<ProxyBinding, ApiError> {
        for binding in self.proxy_bindings(actor, workspace).await? {
            let matches = if let Some(id) = provider.strip_prefix("custom-") {
                binding.id == id && binding.endpoint.is_some()
            } else {
                binding.agent == provider && binding.endpoint.is_none()
            };
            if matches
                && crate::routes::workspace_model_controls::model_allowed(
                    &self.pool,
                    workspace,
                    &binding.owner,
                    &binding.id,
                    model,
                )
                .await?
            {
                return Ok(binding);
            }
        }
        Err(ApiError::conflict("workspace_model_connection_required"))
    }
}
