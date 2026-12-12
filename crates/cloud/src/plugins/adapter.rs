//! Agent-created API adapters are immutable personal drafts until the owner connects.
use super::*;

impl PluginControl {
    pub(super) async fn create_adapter(
        &self,
        identity: &PluginIdentity,
        name: &str,
        adapter: &Value,
    ) -> Result<Value, ApiError> {
        let subject = if identity.organization() {
            identity
                .member
                .as_deref()
                .ok_or_else(|| ApiError::forbidden("plugin_creator_required"))?
        } else {
            &identity.subject
        };
        let tenant = format!("personal:{subject}");
        let name = name.trim();
        if name.is_empty()
            || name.chars().count() > 60
            || name.chars().any(char::is_control)
            || serde_json::to_vec(adapter).map_err(|_| invalid())?.len() > 64 * 1024
        {
            return Err(invalid());
        }
        let _guard = self.admit(&tenant).await?;
        let _changes = self.views.changes(&tenant);
        let tested = self
            .engine(json!({"operation":"validateAdapter","adapter":adapter}))
            .await?;
        if tested["valid"] != true {
            return Ok(
                json!({"state":"validationFailed","issue":tested["issue"],"fixtureIndex":tested["fixtureIndex"],"message":"Check the adapter fields and ensure every tool has a fixture matching its exact URL, method and JSON body. No draft was stored."}),
            );
        }
        let endpoint = tested["endpoint"].as_str().ok_or_else(failed)?;
        self.config.policy.parse(endpoint)?;
        let header = adapter
            .get("apiKeyHeader")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if header.as_deref().is_some_and(|h| !valid_header_name(h)) {
            return Err(invalid());
        }
        let server = CustomServer {
            name: name.into(),
            endpoint: endpoint.into(),
            header,
            adapter: Some(adapter.clone()),
        };
        let fingerprint = digest(&serde_json::to_string(&server).map_err(|_| invalid())?);
        let id = format!("custom-{}", &fingerprint[..32]);
        let existing: Option<String> = sqlx::query_scalar(
            "SELECT sealed FROM zuse_plugin_servers WHERE tenant_id=$1 AND server_id=$2",
        )
        .bind(&tenant)
        .bind(&id)
        .fetch_optional(&self.pool)
        .await?;
        if let Some(sealed) = existing {
            let old: CustomServer = self.open("server", &tenant, &id, &sealed)?;
            if serde_json::to_value(old).map_err(|_| failed())?
                != serde_json::to_value(&server).map_err(|_| failed())?
            {
                return Err(ApiError::conflict(
                    "plugin_definition_changed_reconnect_required",
                ));
            }
        } else {
            let count: i64 =
                sqlx::query_scalar("SELECT count(*) FROM zuse_plugin_servers WHERE tenant_id=$1")
                    .bind(&tenant)
                    .fetch_one(&self.pool)
                    .await?;
            if count >= MAX_SERVERS {
                return Err(PluginFailure::LimitReached.into());
            }
            let sealed = self.seal("server", &tenant, &id, &server)?;
            sqlx::query("INSERT INTO zuse_plugin_servers(tenant_id,server_id,sealed,created_at) VALUES($1,$2,$3,$4)")
                .bind(&tenant).bind(&id).bind(sealed).bind(now()).execute(&self.pool).await?;
        }
        let tools = adapter["tools"].as_array().ok_or_else(failed)?;
        let reads = tools.iter().filter(|tool| tool["readOnly"] == true).count();
        let summary = format!(
            "Hosted by Zuse · {} · {} read tools, {} write tools. Connect to use it in desktop, cloud and automations.",
            adapter["origin"].as_str().ok_or_else(failed)?,
            reads,
            tools.len() - reads
        );
        Ok(
            json!({"pluginId":id,"name":name,"summary":summary,"revision":fingerprint,"testsPassed":tested["tests"],"state":"readyToConnect","execution":"managed","connected":false}),
        )
    }

    pub(super) async fn adapter_health(
        &self,
        definition: &Definition,
        headers: HeaderMap,
    ) -> Result<(), ApiError> {
        let url = self.config.policy.parse(&definition.endpoint)?;
        let response = self
            .http
            .get(url)
            .headers(headers)
            .send()
            .await
            .map_err(|_| ApiError::from(PluginFailure::Unreachable))?;
        if !response.status().is_success() {
            return Err(if matches!(response.status().as_u16(), 401 | 403) {
                PluginFailure::CredentialsRejected
            } else {
                PluginFailure::Unreachable
            }
            .into());
        }
        egress::bounded(response, 1024 * 1024).await?;
        Ok(())
    }
}
