//! Agent-created API adapters are immutable personal drafts until the owner connects.
use super::*;

fn valid_adapter_header(header: &str) -> bool {
    valid_header_name(header)
        && !matches!(
            header.to_ascii_lowercase().as_str(),
            "cookie" | "proxy-authorization" | "proxy-connection"
        )
}

/// The subset of a validated declaration displayed to people reviewing access.
#[derive(Deserialize)]
pub(super) struct Metadata<'a> {
    origin: &'a str,
    #[serde(borrow)]
    tools: Vec<Tool<'a>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Tool<'a> {
    name: &'a str,
    read_only: bool,
}

impl Metadata<'_> {
    pub(super) fn description(&self) -> String {
        let tools = self
            .tools
            .iter()
            .map(|tool| {
                let mode = if tool.read_only { "read" } else { "write" };
                format!("{} ({mode})", tool.name)
            })
            .collect::<Vec<_>>()
            .join(", ");
        format!("Hosted by Zuse · {} · {tools}", self.origin)
    }

    fn summary(&self, workspace: bool, connected: bool, available: bool) -> String {
        let reads = self.tools.iter().filter(|tool| tool.read_only).count();
        let writes = self.tools.len() - reads;
        let action = if available {
            "Available in this chat."
        } else if workspace && connected {
            "Connected to your account. Share it in workspace Plugins to use it in this chat."
        } else if workspace {
            "Connect to your account, then share it in workspace Plugins to use it in this chat."
        } else {
            "Connect to your account to use it in this chat."
        };
        format!("{} · Read: {reads}, write: {writes}. {action}", self.origin)
    }
}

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
        if header.as_deref().is_some_and(|h| !valid_adapter_header(h)) {
            return Err(invalid());
        }
        let metadata = Metadata::deserialize(adapter).map_err(|_| invalid())?;
        let server = CustomServer {
            name: name.into(),
            endpoint: endpoint.into(),
            header,
            adapter: Some(adapter.clone()),
        };
        let fingerprint = digest(&serde_json::to_string(&server).map_err(|_| invalid())?);
        let id = format!("custom-{}", &fingerprint[..32]);
        let existing: Option<(String, bool)> = sqlx::query_as(
            "SELECT sealed, EXISTS (
                SELECT 1 FROM zuse_plugin_connections
                WHERE tenant_id=$1 AND plugin_id=$2 AND subject=$3 AND enabled AND state='connected'
            ) FROM zuse_plugin_servers WHERE tenant_id=$1 AND server_id=$2",
        )
        .bind(&tenant)
        .bind(&id)
        .bind(subject)
        .fetch_optional(&self.pool)
        .await?;
        let personal = if let Some((sealed, connected)) = existing {
            let old: CustomServer = self.open("server", &tenant, &id, &sealed)?;
            if serde_json::to_value(old).map_err(|_| failed())?
                != serde_json::to_value(&server).map_err(|_| failed())?
            {
                return Err(ApiError::conflict(
                    "plugin_definition_changed_reconnect_required",
                ));
            }
            connected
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
            false
        };
        // Sharing moves the sign-in into the workspace. Only discovery in the
        // originating chat can tell whether that sign-in is usable there.
        let available = if identity.organization() {
            self.effective_plugins(identity)
                .await?
                .usable()
                .iter()
                .any(|(row, _)| row.plugin_id == id)
        } else {
            personal
        };
        let connected = personal || available;
        Ok(json!({
            "pluginId": id, "name": name, "revision": fingerprint,
            "summary": metadata.summary(identity.organization(), connected, available),
            "testsPassed": tested["tests"], "execution": "managed",
            "state": if connected { "connected" } else { "readyToConnect" },
            "connected": connected, "availableToChat": available,
        }))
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

#[test]
fn adapter_header_contract() {
    #[derive(Deserialize)]
    struct Case {
        header: String,
        valid: bool,
    }
    let cases: Vec<Case> =
        serde_json::from_str(include_str!("../../../mcp/src/plugin-header-cases.json")).unwrap();
    for case in cases {
        assert_eq!(
            valid_adapter_header(&case.header),
            case.valid,
            "{:?}",
            case.header
        );
    }
}
