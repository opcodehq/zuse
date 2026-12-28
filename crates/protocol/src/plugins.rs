//! Managed plugin contracts shared by browser, desktop and agent gateway.
use crate::secret_reference::holds_reference;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// Identifier prefix for servers that run as local processes on the engine host.
pub const LOCAL_SERVER_PREFIX: &str = "local-";
pub fn is_local_server(id: &str) -> bool {
    id.starts_with(LOCAL_SERVER_PREFIX)
}

/// What an agent or person is told when a plugin call failed on Zuse's own
/// side (plugin service busy, timed out or briefly down). The connection
/// itself is fine, so this never suggests reconnecting it.
pub const PLUGINS_BUSY_MESSAGE: &str = "Plugins are busy right now; try again in a moment.";

/// API failure codes that mean Zuse's plugin service was briefly unable to
/// serve the request, not that a connection or its provider failed. Safe to
/// retry later; never a reason to reconnect.
pub fn plugin_failure_is_transient(code: &str) -> bool {
    matches!(
        code,
        "plugins_busy"
            | "plugins_unavailable"
            | "plugin_operation_interrupted"
            | "executor_unavailable"
            | "executor_start_failed"
            | "executor_protocol_failed"
            | "cloud_database_unavailable"
    )
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PluginReturnTo {
    Web,
    Desktop { port: u16 },
}

#[derive(Clone, Serialize, Deserialize)]
pub struct PluginApiKey {
    pub header: String,
    pub value: String,
}

// Requests containing credentials intentionally do not implement Debug.
#[derive(Clone, Serialize, Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PluginRequest {
    List {
        #[serde(skip_serializing_if = "Option::is_none")]
        tenant_id: Option<String>,
    },
    Connect {
        tenant_id: String,
        plugin_id: String,
        label: String,
        request_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        return_to: Option<PluginReturnTo>,
        #[serde(skip_serializing_if = "Option::is_none")]
        api_key: Option<String>,
        /// A workspace plugin this connection serves: the member's own sign-in
        /// for an "each member signs in" plugin, or a reconnect of a
        /// shared-account plugin that needs connection.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workspace_plugin_id: Option<String>,
        /// An existing connection to replace in-place once sign-in succeeds.
        /// While pending (or if cancelled/failed), the existing connection stays intact.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reconnect_connection_id: Option<String>,
    },
    AddServer {
        tenant_id: String,
        request_id: String,
        name: String,
        url: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        api_key: Option<PluginApiKey>,
        #[serde(skip_serializing_if = "Option::is_none")]
        return_to: Option<PluginReturnTo>,
    },
    /// An MCP server run or reached from the engine host: a stdio `command`, or a
    /// `url` with `headers` (credentials, like `env`). It never reaches the hosted API.
    AddLocalServer {
        tenant_id: String,
        request_id: String,
        name: String,
        #[serde(default)]
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        headers: BTreeMap<String, String>,
    },
    RemoveServer {
        tenant_id: String,
        plugin_id: String,
    },
    Poll {
        tenant_id: String,
        attempt_id: String,
    },
    Cancel {
        tenant_id: String,
        attempt_id: String,
    },
    Complete {
        tenant_id: String,
        ticket: String,
    },
    Disconnect {
        tenant_id: String,
        connection_id: String,
    },
    Rename {
        tenant_id: String,
        connection_id: String,
        label: String,
    },
    SetEnabled {
        tenant_id: String,
        connection_id: String,
        enabled: bool,
    },
    /// Moves the caller's personal connection `connection_id` (with its
    /// sign-in) into the workspace `tenant_id` under the unique `label`.
    Share {
        tenant_id: String,
        connection_id: String,
        label: String,
        sign_in: PluginSignIn,
    },
    /// Moves a workspace plugin back to its sharer's personal plugins.
    Unshare {
        tenant_id: String,
        connection_id: String,
    },
}

impl PluginRequest {
    /// Whether this asks Zuse's servers to keep a 1Password reference as a key.
    pub fn hosts_reference(&self) -> bool {
        let key = match self {
            Self::Connect { api_key, .. } => api_key.as_deref(),
            Self::AddServer { api_key, .. } => api_key.as_ref().map(|key| key.value.as_str()),
            _ => None,
        };
        key.is_some_and(holds_reference)
    }
    pub fn tenant_id(&self) -> Option<&str> {
        match self {
            Self::List { tenant_id } => tenant_id.as_deref(),
            Self::Connect { tenant_id, .. }
            | Self::AddServer { tenant_id, .. }
            | Self::AddLocalServer { tenant_id, .. }
            | Self::RemoveServer { tenant_id, .. }
            | Self::Poll { tenant_id, .. }
            | Self::Cancel { tenant_id, .. }
            | Self::Complete { tenant_id, .. }
            | Self::Disconnect { tenant_id, .. }
            | Self::Rename { tenant_id, .. }
            | Self::SetEnabled { tenant_id, .. }
            | Self::Share { tenant_id, .. }
            | Self::Unshare { tenant_id, .. } => Some(tenant_id),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum PluginToolRequest {
    /// Stores a tested, immutable API adapter draft. It is not connected until
    /// the person installs it through the normal credential UI.
    CreateAdapter {
        name: String,
        adapter: Value,
    },
    List,
    Search {
        query: String,
    },
    Schema {
        address: String,
    },
    Call {
        address: String,
        arguments: Map<String, Value>,
    },
}

impl PluginToolRequest {
    pub fn invokes_external_tool(&self) -> bool {
        matches!(self, Self::Call { .. } | Self::CreateAdapter { .. })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginTenant {
    pub id: String,
    pub kind: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginDefinition {
    pub id: String,
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub domain: String,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub featured: bool,
    #[serde(default)]
    pub custom: bool,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub api_key_header: Option<String>,
    /// Present only on local servers: the stdio command line, or the URL without
    /// credentials or query. Environment and header values are never included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PluginConnectionState {
    Connecting,
    Connected,
    NeedsAuth,
    Error,
}

/// How members use a workspace plugin that signs in to an account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PluginSignIn {
    /// The sharer's sign-in serves every member.
    Shared,
    /// Each member connects their own account.
    Member,
}
impl PluginSignIn {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Shared => "shared",
            Self::Member => "member",
        }
    }
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "shared" => Some(Self::Shared),
            "member" => Some(Self::Member),
            _ => None,
        }
    }
}

/// The member who shared a workspace plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginSharer {
    pub membership_id: String,
    #[serde(default)]
    pub name: String,
}

/// `owner` is `user` (Personal) or `organization` (Workspace). Rows of a
/// workspace snapshot also include the caller's personal plugins, which name
/// their own `tenant_id`; management requests for a row use that tenant.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginConnection {
    pub id: String,
    pub plugin_id: String,
    pub label: String,
    pub owner: String,
    pub state: PluginConnectionState,
    pub created_at: f64,
    #[serde(default = "enabled")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tenant_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_by: Option<PluginSharer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign_in: Option<PluginSignIn>,
    /// The caller's own sign-in for an "each member signs in" plugin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member_connection_id: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub can_share: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub can_unshare: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub can_remove: bool,
    /// A personal plugin with the same name takes precedence in chats.
    #[serde(default, skip_serializing_if = "is_false")]
    pub shadowed: bool,
}
impl PluginConnection {
    pub fn new(
        id: String,
        plugin_id: String,
        label: String,
        owner: &str,
        state: PluginConnectionState,
        created_at: f64,
        enabled: bool,
    ) -> Self {
        Self {
            id,
            plugin_id,
            label,
            owner: owner.into(),
            state,
            created_at,
            enabled,
            tenant_id: None,
            shared_by: None,
            sign_in: None,
            member_connection_id: None,
            can_share: false,
            can_unshare: false,
            can_remove: false,
            shadowed: false,
        }
    }
}
fn enabled() -> bool {
    true
}
fn is_false(value: &bool) -> bool {
    !*value
}

/// Comparison key for plugin names: personal plugins win over workspace
/// plugins with the same key, and workspace names are unique by it.
pub fn plugin_name_key(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Why a name cannot identify a plugin in a workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginNameError {
    Required,
    TooLong,
    Generic,
    Taken,
}
impl PluginNameError {
    /// Stable API error code.
    pub fn code(self) -> &'static str {
        match self {
            Self::Required => "plugin_name_required",
            Self::TooLong => "plugin_name_too_long",
            Self::Generic => "plugin_name_generic",
            Self::Taken => "plugin_name_taken",
        }
    }
    pub fn from_code(code: &str) -> Option<Self> {
        [Self::Required, Self::TooLong, Self::Generic, Self::Taken]
            .into_iter()
            .find(|error| error.code() == code)
    }
    pub fn message(self) -> &'static str {
        match self {
            Self::Required => "Enter a name for this plugin.",
            Self::TooLong => "Use a name of at most 80 characters.",
            Self::Generic => "Use a name that tells teammates what this plugin connects to.",
            Self::Taken => {
                "This workspace already has a plugin with this name. Choose another name."
            }
        }
    }
}

const GENERIC_NAMES: [&str; 20] = [
    "plugin",
    "plugins",
    "mcp",
    "mcp server",
    "server",
    "tool",
    "tools",
    "connection",
    "account",
    "integration",
    "default",
    "test",
    "untitled",
    "new",
    "new plugin",
    "my plugin",
    "custom",
    "api",
    "personal",
    "workspace",
];

/// Validates the name of a plugin shared with a workspace: non-empty, not a
/// generic word, and unique (case- and spacing-insensitive) among `existing`.
pub fn validate_workspace_plugin_name<'a>(
    name: &str,
    existing: impl IntoIterator<Item = &'a str>,
) -> Result<String, PluginNameError> {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return Err(PluginNameError::Required);
    }
    if name.chars().count() > 80 {
        return Err(PluginNameError::TooLong);
    }
    let key = plugin_name_key(&name);
    if GENERIC_NAMES.contains(&key.as_str()) || !key.chars().any(char::is_alphanumeric) {
        return Err(PluginNameError::Generic);
    }
    if existing
        .into_iter()
        .any(|other| plugin_name_key(other) == key)
    {
        return Err(PluginNameError::Taken);
    }
    Ok(name)
}

/// A plugin connected on the previous plugin service, to connect once more.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MovedPlugin {
    pub plugin_id: String,
    pub name: String,
    /// A server added by URL: it is added again, not signed in to.
    #[serde(default)]
    pub custom: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PluginResponse {
    Snapshot {
        #[serde(default = "enabled")]
        can_manage: bool,
        tenants: Vec<PluginTenant>,
        tenant_id: String,
        endpoint: String,
        catalog: Vec<PluginDefinition>,
        connections: Vec<PluginConnection>,
        /// Plugins this workspace had on the previous plugin service and has
        /// not connected again here. Filled in by the desktop engine; the
        /// hosted API never sends it.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        moved: Vec<MovedPlugin>,
    },
    Attempt {
        id: String,
        connection_id: String,
        state: String,
        authorization_url: Option<String>,
        expires_at: f64,
        #[serde(default)]
        error: Option<String>,
        #[serde(default)]
        plugin_id: String,
    },
    Ok,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn only_our_side_plugin_failures_are_transient() {
        for code in [
            "plugins_busy",
            "executor_unavailable",
            "cloud_database_unavailable",
        ] {
            assert!(plugin_failure_is_transient(code), "{code}");
        }
        for code in [
            "plugin_needs_auth",
            "plugin_credentials_rejected",
            "plugin_app_evaluation_failed",
            "plugin_unreachable",
            "http_503",
        ] {
            assert!(!plugin_failure_is_transient(code), "{code}");
        }
    }
    #[test]
    fn workspace_plugin_names_must_be_clear_and_unique() {
        let existing = ["Linear", "Team  Notion"];
        assert_eq!(
            validate_workspace_plugin_name("  Acme   Linear ", existing),
            Ok("Acme Linear".into())
        );
        assert_eq!(
            validate_workspace_plugin_name("   ", existing),
            Err(PluginNameError::Required)
        );
        assert_eq!(
            validate_workspace_plugin_name("MCP Server", existing),
            Err(PluginNameError::Generic)
        );
        assert_eq!(
            validate_workspace_plugin_name("---", existing),
            Err(PluginNameError::Generic)
        );
        assert_eq!(
            validate_workspace_plugin_name("linear", existing),
            Err(PluginNameError::Taken)
        );
        assert_eq!(
            validate_workspace_plugin_name("team notion", existing),
            Err(PluginNameError::Taken)
        );
        assert_eq!(
            validate_workspace_plugin_name(&"x".repeat(81), existing),
            Err(PluginNameError::TooLong)
        );
        for error in [
            PluginNameError::Required,
            PluginNameError::TooLong,
            PluginNameError::Generic,
            PluginNameError::Taken,
        ] {
            assert_eq!(PluginNameError::from_code(error.code()), Some(error));
        }
    }
    #[test]
    fn creating_a_generated_draft_requires_session_permission() {
        let request: PluginToolRequest =
            serde_json::from_value(json!({"action":"createAdapter","name":"Reports","adapter":{}}))
                .unwrap();
        assert!(request.invokes_external_tool());
        assert!(!PluginToolRequest::List.invokes_external_tool());
    }

    #[test]
    fn sharing_requests_and_owner_fields_keep_a_compatible_wire_shape() {
        let share: PluginRequest = serde_json::from_value(json!({
            "action":"share","tenantId":"organization:team","connectionId":"c1",
            "label":"Team Linear","signIn":"member"
        }))
        .unwrap();
        assert_eq!(share.tenant_id(), Some("organization:team"));
        let connect: PluginRequest = serde_json::from_value(json!({
            "action":"connect","tenantId":"organization:team","pluginId":"linear",
            "label":"","requestId":"r"
        }))
        .unwrap();
        let PluginRequest::Connect {
            workspace_plugin_id,
            ..
        } = connect
        else {
            panic!("expected connect");
        };
        assert!(workspace_plugin_id.is_none());
        // Older rows decode and plain rows stay compact.
        let row: PluginConnection = serde_json::from_value(json!({
            "id":"c1","pluginId":"linear","label":"Linear","owner":"user",
            "state":"connected","createdAt":1.0
        }))
        .unwrap();
        assert!(row.enabled && !row.can_share && row.shared_by.is_none());
        let wire = serde_json::to_value(&row).unwrap();
        assert!(wire.get("canShare").is_none() && wire.get("sharedBy").is_none());
    }
    #[test]
    fn remote_server_requests_keep_their_wire_shape_and_local_requests_stay_distinct() {
        let remote = PluginRequest::AddServer {
            tenant_id: "personal:user".into(),
            request_id: "request".into(),
            name: "Tools".into(),
            url: "https://tools.example/mcp".into(),
            api_key: None,
            return_to: Some(PluginReturnTo::Web),
        };
        assert_eq!(
            serde_json::to_string(&remote).unwrap(),
            r#"{"action":"addServer","tenantId":"personal:user","requestId":"request","name":"Tools","url":"https://tools.example/mcp","returnTo":{"kind":"web"}}"#
        );
        let local: PluginRequest = serde_json::from_value(json!({
            "action":"addLocalServer","tenantId":"personal:user","requestId":"request",
            "name":"Files","command":"npx","args":["-y","server"],"env":{"TOKEN":"value"}
        }))
        .unwrap();
        let PluginRequest::AddLocalServer { args, env, .. } = &local else {
            panic!("expected a local server request");
        };
        assert_eq!(args, &["-y", "server"]);
        assert_eq!(env["TOKEN"], "value");
        assert_eq!(local.tenant_id(), Some("personal:user"));
        // Stdio requests keep their wire shape; URL requests omit the command.
        let wire = serde_json::to_value(&local).unwrap();
        assert!(wire.get("url").is_none() && wire.get("headers").is_none());
        let remote_local: PluginRequest = serde_json::from_value(json!({
            "action":"addLocalServer","tenantId":"personal:user","requestId":"request",
            "name":"Dev","url":"http://localhost:3000/mcp","headers":{"X-Key":"value"}
        }))
        .unwrap();
        let PluginRequest::AddLocalServer {
            command,
            url,
            headers,
            ..
        } = &remote_local
        else {
            panic!("expected a local server request");
        };
        assert!(command.is_empty());
        assert_eq!(url.as_deref(), Some("http://localhost:3000/mcp"));
        assert_eq!(headers["X-Key"], "value");
        let definition: PluginDefinition =
            serde_json::from_value(json!({"id":"hosted","name":"Hosted","description":""}))
                .unwrap();
        assert!(definition.command.is_none());
        assert!(
            serde_json::to_value(&definition)
                .unwrap()
                .get("command")
                .is_none()
        );
        assert!(is_local_server("local-1") && !is_local_server("hosted"));
    }
}
