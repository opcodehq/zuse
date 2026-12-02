//! Claude Code through a CLIProxyAPI, beside the CLI's own login.
//!
//! Some people run a proxy that serves the Anthropic Messages API and pools
//! several Claude subscriptions behind it (CLIProxyAPI is the common one:
//! `http://127.0.0.1:8317`, access keys from its `api-keys` config). Zuse does
//! not pool anything itself: it uses the proxy saved in Settings, else one it
//! finds running here (its config file's port and keys, else the default
//! port). The proxy is its own picker entry ([`HarnessId::ClaudeProxy`]); a
//! chat on it runs Claude Code with `ANTHROPIC_BASE_URL` and
//! `ANTHROPIC_AUTH_TOKEN`.
//!
//! - **Launch**: a Claude request names its connection in
//!   [`zuse_providers::claude::CONNECTION_OPTION`] (`proxy`, else the
//!   account). The engine stamps it with the proxy's identity, so a run
//!   stamped differently from its live process gets a new one. A proxy run
//!   whose proxy is missing or down fails; it never runs on the account.
//! - **Store**: `{data_dir}/agent-accounts/claude-connection.json`,
//!   owner-only. The key never leaves the engine. `mode: proxy` there is the
//!   device-wide switch from before the proxy had its own entry: the chats
//!   from then name the proxy, once.

use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use zuse_protocol::{
    ChatConfig, ClaudeConnection, ClaudeConnectionMode, HarnessId, Model, ProxyHealth, RunRequest,
};
use zuse_providers::claude::{
    CONNECTION_OPTION, DIRECT_CONNECTION as DIRECT, PROXY_CONNECTION as PROXY, asks_computer,
    connection_options,
};
use zuse_providers::credentials::ACCOUNT_OPTION;

use super::{AgentAccounts, lock, write_file_atomic};
use crate::EngineError;
use crate::registry::HarnessDescriptor;
use crate::repos::home_dir;

/// CLIProxyAPI's default listen address.
const DEFAULT_PROXY_URL: &str = "http://127.0.0.1:8317";
/// What a key-less proxy receives, so the CLI never forwards its own OAuth
/// token to a third-party endpoint.
const NO_KEY: &str = "zuse-no-key";
/// How long a launch waits to learn whether the proxy is up.
const LAUNCH_PROBE: Duration = Duration::from_millis(400);
const LIST_PROBE: Duration = Duration::from_secs(5);
const NO_PROXY: &str =
    "No CLIProxyAPI is set up on this computer. Add it in Settings, or pick another model.";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ConnectionStore {
    #[serde(default)]
    mode: ClaudeConnectionMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    proxy: Option<Endpoint>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    hidden: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    migrated: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    found: Option<Endpoint>,
    #[serde(skip)]
    forgets: u64,
}

impl ConnectionStore {
    pub(super) fn load(file: &std::path::Path) -> Self {
        std::fs::read_to_string(file)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    fn endpoint(&self) -> Option<&Endpoint> {
        self.proxy.as_ref().or(self.found.as_ref())
    }

    fn proxy_is_claude_default(&self) -> bool {
        self.mode == ClaudeConnectionMode::Proxy && !self.hidden && self.endpoint().is_some()
    }

    fn at(&self, base_url: &str) -> Option<Endpoint> {
        self.endpoint().filter(|p| p.base_url == base_url).cloned()
    }
}

fn proxied(request: &RunRequest) -> bool {
    request
        .model_options
        .get(zuse_providers::claude::CONNECTION_OPTION)
        .and_then(Value::as_str)
        .is_some_and(|connection| connection.starts_with(PROXY))
}

pub fn claude_chat_config(
    harness: &mut HarnessId,
    options: &mut serde_json::Map<String, Value>,
    chat: Option<&ChatConfig>,
    computer: Option<&str>,
) {
    if *harness == HarnessId::ClaudeProxy {
        *harness = HarnessId::ClaudeCode;
        options.remove(ACCOUNT_OPTION);
        options.insert(CONNECTION_OPTION.into(), PROXY.into());
    }
    if *harness != HarnessId::ClaudeCode {
        return;
    }
    let mut connection = connection_options(options);
    if (connection.is_empty() || asks_computer(&connection))
        && let Some(chat) = chat.filter(|chat| chat.harness == HarnessId::ClaudeCode)
        && !connection_options(&chat.model_options).is_empty()
    {
        connection = connection_options(&chat.model_options);
    }
    if connection.is_empty() {
        connection.insert(CONNECTION_OPTION.into(), DIRECT.into());
    }
    if let Some(computer) = computer.filter(|_| asks_computer(&connection)) {
        connection.insert(CONNECTION_OPTION.into(), computer.into());
    }
    options.remove(ACCOUNT_OPTION);
    options.remove(CONNECTION_OPTION);
    options.extend(connection);
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Endpoint {
    base_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    api_key: Option<String>,
}

impl Endpoint {
    fn not_answering(&self) -> String {
        format!(
            "CLIProxyAPI isn't answering at {}. Start it, or pick another model.",
            self.base_url
        )
    }

    /// Changes whenever the address or key does, so a live process launched
    /// against the old one is replaced. The key itself is hashed, not stamped.
    fn stamp(&self) -> String {
        let digest = Sha256::digest(
            format!(
                "{}\n{}",
                self.base_url,
                self.api_key.as_deref().unwrap_or("")
            )
            .as_bytes(),
        );
        let short: String = digest.iter().take(6).map(|b| format!("{b:02x}")).collect();
        format!("{PROXY}-{short}")
    }

    fn environment(&self) -> zuse_providers::credentials::ChildEnvironment {
        let key = self.api_key.clone().unwrap_or_else(|| NO_KEY.into());
        zuse_providers::credentials::ChildEnvironment::new(
            "ANTHROPIC_BASE_URL",
            Zeroizing::new(self.base_url.clone()),
        )
        .and("ANTHROPIC_AUTH_TOKEN", Zeroizing::new(key))
    }

    fn host_port(&self) -> Option<(String, u16)> {
        let url = reqwest::Url::parse(&self.base_url).ok()?;
        Some((url.host_str()?.to_owned(), url.port_or_known_default()?))
    }
}

/// What `SetClaudeConnection` asks for.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetClaudeConnection {
    #[serde(default)]
    pub base_url: Option<String>,
    /// `Some("")` clears a saved key; `None` keeps it for the same address.
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub enabled: Option<bool>,
}

impl AgentAccounts {
    fn connection_file(&self) -> PathBuf {
        self.inner.config.root_dir().join("claude-connection.json")
    }

    fn update_connection(
        &self,
        change: impl FnOnce(&mut ConnectionStore),
    ) -> Result<(), EngineError> {
        self.inner.config.private_root()?;
        let mut store = lock(&self.inner.connection);
        let mut next = store.clone();
        change(&mut next);
        let json = serde_json::to_string_pretty(&next)
            .map_err(|e| EngineError::Other(format!("serialize connection: {e}")))?;
        write_file_atomic(&self.connection_file(), json.as_bytes(), true)?;
        *store = next;
        Ok(())
    }

    pub fn adopt_legacy_proxy_chats(
        &self,
        workspace: &crate::WorkspaceHost,
        key: String,
        default: HarnessId,
    ) {
        let store = lock(&self.inner.connection).clone();
        if store.mode != ClaudeConnectionMode::Proxy || store.migrated.contains(&key) {
            return;
        }
        let warn =
            |error: &EngineError| tracing::warn!(%error, "Claude chats could not keep their proxy");
        let _ = workspace.name_claude_connection(default).inspect_err(warn);
        let accounts = self.clone();
        workspace.once_synced(move |workspace| {
            let _ = workspace
                .name_claude_connection(default)
                .and_then(|()| accounts.update_connection(|store| store.migrated.push(key)))
                .inspect_err(warn);
        });
    }

    pub fn claude_default(&self) -> &'static str {
        let proxy = lock(&self.inner.connection).proxy_is_claude_default();
        if proxy { PROXY } else { DIRECT }
    }

    /// The stamp a Claude run carries: `direct`, or its proxy's.
    pub fn claude_connection(&self, request: &RunRequest) -> String {
        if !proxied(request) {
            return DIRECT.into();
        }
        lock(&self.inner.connection)
            .endpoint()
            .map_or_else(|| PROXY.into(), Endpoint::stamp)
    }

    async fn claude_proxy(&self) -> (Option<Endpoint>, ConnectionStore) {
        let (mut found, forgets) = (None, lock(&self.inner.connection).forgets);
        if lock(&self.inner.connection).proxy.is_none() {
            found = self.detect_local_proxy().await;
        }
        if found.is_some() && found != lock(&self.inner.connection).found {
            let _ = self.update_connection(|store| {
                if store.forgets == forgets {
                    store.found = found.clone();
                }
            });
        }
        let store = lock(&self.inner.connection).clone();
        let found = found.filter(|_| store.forgets == forgets);
        (store.proxy.clone().or(found).or(store.found.clone()), store)
    }

    /// The environment of one Claude process: its proxy's for a proxy run,
    /// none (the CLI's own login) otherwise.
    pub async fn claude_launch_environment(
        &self,
        request: Option<&RunRequest>,
    ) -> Result<Option<zuse_providers::credentials::ChildEnvironment>, String> {
        if !request.is_some_and(proxied) {
            return Ok(None);
        }
        let proxy = self.claude_proxy().await.0.ok_or(NO_PROXY)?;
        if !accepts_connections(&proxy).await {
            return Err(proxy.not_answering());
        }
        Ok(Some(proxy.environment()))
    }

    /// The proxy in use, with its health checked.
    pub async fn get_claude_connection(&self) -> ClaudeConnection {
        let (proxy, store) = self.claude_proxy().await;
        let mut view = ClaudeConnection {
            mode: store.mode,
            base_url: proxy.as_ref().map(|p| p.base_url.clone()),
            has_key: proxy.as_ref().is_some_and(|p| p.api_key.is_some()),
            saved: store.proxy.is_some(),
            enabled: !store.hidden,
            health: None,
            message: None,
        };
        if let Some(proxy) = &proxy {
            let (health, message) = match self.check_endpoint(proxy).await {
                Ok(_) => (ProxyHealth::Connected, None),
                Err(Check::Unreachable(m)) => (ProxyHealth::Unreachable, Some(m)),
                Err(Check::Rejected(m)) => (ProxyHealth::Rejected, Some(m)),
            };
            view.health = Some(health);
            view.message = message;
        }
        view
    }

    pub async fn set_claude_connection(
        &self,
        request: SetClaudeConnection,
    ) -> Result<ClaudeConnection, EngineError> {
        let (mut proxy, mut inherited, mut stale) = (None, None, false);
        let forgets = lock(&self.inner.connection).forgets;
        if let Some(address) = request
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|a| !a.is_empty())
        {
            let mut endpoint = parse_endpoint(address)?;
            match request.api_key.as_deref().map(str::trim) {
                Some("") => endpoint.api_key = None,
                Some(key) => endpoint.api_key = Some(key.to_owned()),
                // Same address, no new key: keep the one in use.
                None if endpoint.api_key.is_none() => {
                    let current = lock(&self.inner.connection).at(&endpoint.base_url);
                    endpoint.api_key = current.as_ref().and_then(|p| p.api_key.clone());
                    inherited = Some((endpoint.base_url.clone(), current));
                }
                None => {}
            }
            self.check_endpoint(&endpoint)
                .await
                .map_err(|c| EngineError::Other(c.message()))?;
            proxy = Some(endpoint);
        }
        self.update_connection(|store| {
            stale = proxy.is_some() && store.forgets != forgets
                || inherited.is_some_and(|(base_url, from)| store.at(&base_url) != from);
            if let Some(enabled) = request.enabled.filter(|_| !stale) {
                store.hidden = !enabled;
            }
            if proxy.is_some() && !stale {
                store.proxy = proxy;
            }
        })?;
        if stale {
            return Err(EngineError::Other("CLIProxyAPI changed. Try again.".into()));
        }
        Ok(self.get_claude_connection().await)
    }

    /// Forget the saved proxy and its On/Off. Chats on it keep naming it.
    pub async fn forget_claude_proxy(&self) -> Result<ClaudeConnection, EngineError> {
        self.update_connection(|store| {
            store.proxy = None;
            store.found = None;
            store.hidden = false;
            store.forgets += 1;
        })?;
        Ok(self.get_claude_connection().await)
    }

    pub async fn claude_proxy_descriptor(
        &self,
        claude: &HarnessDescriptor,
    ) -> Option<HarnessDescriptor> {
        let (proxy, store) = self.claude_proxy().await;
        let working = self.check_endpoint(proxy.as_ref()?).await.is_ok();
        Some(HarnessDescriptor {
            id: HarnessId::ClaudeProxy,
            name: "CLIProxyAPI".into(),
            can_install: false,
            enabled: Some(!store.hidden),
            signed_in: Some(working),
            claude_default: store.proxy_is_claude_default(),
            ..claude.clone()
        })
    }

    pub async fn claude_proxy_models(&self) -> Result<Vec<Model>, EngineError> {
        let (proxy, _) = self.claude_proxy().await;
        let proxy = proxy.ok_or_else(|| EngineError::Other(NO_PROXY.into()))?;
        let listing = self.check_endpoint(&proxy).await.map_err(|c| {
            EngineError::Other(match c {
                Check::Unreachable(_) => proxy.not_answering(),
                c => c.message(),
            })
        })?;
        Ok(zuse_providers::claude::proxy_models(&listing))
    }

    /// A CLIProxyAPI on this machine: its port and access keys from the
    /// first config file found, else the default port with no key. Only an
    /// endpoint that answers `/v1/models` counts.
    async fn detect_local_proxy(&self) -> Option<Endpoint> {
        let config = cliproxy_config_paths()
            .into_iter()
            .find_map(|path| std::fs::read_to_string(path).ok())
            .map(|raw| parse_cliproxy_config(&raw));
        let base_url = config.as_ref().and_then(|c| c.port).map_or_else(
            || DEFAULT_PROXY_URL.into(),
            |port| format!("http://127.0.0.1:{port}"),
        );
        let mut keys: Vec<Option<String>> = config
            .map(|c| c.api_keys.into_iter().map(Some).collect())
            .unwrap_or_default();
        keys.push(None);
        for api_key in keys {
            let endpoint = Endpoint {
                base_url: base_url.clone(),
                api_key,
            };
            if self.check_endpoint(&endpoint).await.is_ok() {
                return Some(endpoint);
            }
        }
        None
    }

    /// `GET {base}/v1/models` with the key both ways proxies accept it; the
    /// listing on success.
    async fn check_endpoint(&self, endpoint: &Endpoint) -> Result<Value, Check> {
        let mut request = self
            .inner
            .http
            .get(format!("{}/v1/models", endpoint.base_url))
            .timeout(LIST_PROBE)
            .header("anthropic-version", "2023-06-01");
        if let Some(key) = &endpoint.api_key {
            request = request.header("x-api-key", key).bearer_auth(key);
        }
        let unreachable = |error: reqwest::Error| {
            Check::Unreachable(if error.is_connect() || error.is_timeout() {
                format!(
                    "Nothing answered at {} — is the proxy running?",
                    endpoint.base_url
                )
            } else {
                format!("Couldn't reach {}: {error}", endpoint.base_url)
            })
        };
        let response = request.send().await.map_err(unreachable)?;
        match response.status().as_u16() {
            200..=299 => {
                let body = response.bytes().await.map_err(unreachable)?;
                match serde_json::from_slice::<Value>(&body) {
                    Ok(listing) if listing["data"].is_array() => Ok(listing),
                    _ => Err(Check::Rejected("The reply isn't a model list.".into())),
                }
            }
            401 | 403 => Err(Check::Rejected(match endpoint.api_key {
                Some(_) => "The proxy rejected that key.".into(),
                None => "The proxy wants an access key.".into(),
            })),
            404 => Err(Check::Rejected(format!(
                "{} answered, but has no Anthropic /v1/models endpoint.",
                endpoint.base_url
            ))),
            status => Err(Check::Rejected(format!(
                "The proxy answered with HTTP {status}."
            ))),
        }
    }
}

#[derive(Debug)]
enum Check {
    Unreachable(String),
    Rejected(String),
}

impl Check {
    fn message(self) -> String {
        match self {
            Check::Unreachable(m) | Check::Rejected(m) => m,
        }
    }
}

async fn accepts_connections(proxy: &Endpoint) -> bool {
    let Some((host, port)) = proxy.host_port() else {
        return false;
    };
    matches!(
        tokio::time::timeout(
            LAUNCH_PROBE,
            tokio::net::TcpStream::connect((host.as_str(), port))
        )
        .await,
        Ok(Ok(_))
    )
}

/// Hands each Claude process the environment of its connection.
pub struct ClaudeConnections(pub AgentAccounts);

#[async_trait::async_trait]
impl zuse_providers::credentials::CredentialResolver for ClaudeConnections {
    /// Unused by the Claude harness, which asks [`Self::environment_for`].
    async fn environment(
        &self,
    ) -> Result<zuse_providers::credentials::ChildEnvironment, zuse_providers::HarnessError> {
        Err(zuse_providers::HarnessError::Protocol(
            "claude-connection-is-direct".into(),
        ))
    }
    async fn environment_for(
        &self,
        request: Option<&RunRequest>,
    ) -> Result<Option<zuse_providers::credentials::ChildEnvironment>, zuse_providers::HarnessError>
    {
        if let Some(environment) = self
            .0
            .selected_environment(zuse_protocol::HarnessId::ClaudeCode, request)
            .await?
        {
            return Ok(Some(environment));
        }
        self.0
            .claude_launch_environment(request)
            .await
            .map_err(zuse_providers::HarnessError::Protocol)
    }
    /// A changed proxy restarts Claude through the run stamp.
    fn revalidates(&self) -> bool {
        false
    }
}

/// `URL [key]` in any order, a bare key (default address), or a pasted env
/// snippet (`export ANTHROPIC_BASE_URL="…"`, `ANTHROPIC_AUTH_TOKEN=…`).
pub(super) fn parse_endpoint(input: &str) -> Result<Endpoint, EngineError> {
    let mut base_url = None;
    let mut api_key = None;
    for raw in input.split_whitespace() {
        if raw == "export" {
            continue;
        }
        let (name, value) = match raw.split_once('=') {
            Some((name, value)) if name.chars().all(|c| c.is_ascii_uppercase() || c == '_') => {
                (Some(name), value)
            }
            _ => (None, raw),
        };
        let value = value.trim_matches(|c| c == '"' || c == '\'');
        if value.is_empty() {
            continue;
        }
        let looks_like_url = value.starts_with("http://")
            || value.starts_with("https://")
            || value.starts_with("localhost:")
            || value.starts_with("127.0.0.1:");
        match name {
            Some("ANTHROPIC_BASE_URL") => base_url = Some(value.to_owned()),
            Some("ANTHROPIC_AUTH_TOKEN" | "ANTHROPIC_API_KEY") => api_key = Some(value.to_owned()),
            Some(_) => {}
            None if looks_like_url => base_url = Some(value.to_owned()),
            None => api_key = Some(value.to_owned()),
        }
    }
    let mut base_url = base_url.unwrap_or_else(|| DEFAULT_PROXY_URL.into());
    if !base_url.contains("://") {
        base_url = format!("http://{base_url}");
    }
    let base_url = base_url
        .trim_end_matches('/')
        .trim_end_matches("/v1")
        .trim_end_matches('/')
        .to_owned();
    let parsed = reqwest::Url::parse(&base_url)
        .map_err(|_| EngineError::Other(format!("“{base_url}” isn't a valid address.")))?;
    if parsed.host_str().is_none() {
        return Err(EngineError::Other(format!("“{base_url}” has no host.")));
    }
    Ok(Endpoint { base_url, api_key })
}

/// Where CLIProxyAPI's config usually lives (its own dir, Homebrew, the XDG
/// config dir, or next to a checkout in the home dir).
fn cliproxy_config_paths() -> Vec<PathBuf> {
    let home = home_dir();
    vec![
        home.join(".cli-proxy-api").join("config.yaml"),
        home.join(".config").join("cliproxyapi").join("config.yaml"),
        home.join(".config")
            .join("cli-proxy-api")
            .join("config.yaml"),
        home.join("cliproxyapi").join("config.yaml"),
        home.join("CLIProxyAPI").join("config.yaml"),
        PathBuf::from("/opt/homebrew/etc/cliproxyapi.conf"),
        PathBuf::from("/usr/local/etc/cliproxyapi.conf"),
    ]
}

#[derive(Debug, Default, PartialEq, Eq)]
struct CliProxyConfig {
    port: Option<u16>,
    api_keys: Vec<String>,
}

/// The two top-level fields we need from CLIProxyAPI's YAML: `port:` and
/// the `api-keys:` list. A line scan — the file is flat at those keys, and
/// pulling in a YAML parser for two fields isn't worth it.
fn parse_cliproxy_config(raw: &str) -> CliProxyConfig {
    let mut config = CliProxyConfig::default();
    let mut in_keys = false;
    for line in raw.lines() {
        let without_comment = line.split(" #").next().unwrap_or(line);
        if without_comment.trim().is_empty() || without_comment.trim_start().starts_with('#') {
            continue;
        }
        let top_level = !line.starts_with([' ', '\t', '-']);
        if top_level {
            in_keys = false;
            let unquote = |v: &str| v.trim().trim_matches(|c| c == '"' || c == '\'').to_owned();
            if let Some(value) = without_comment.strip_prefix("port:") {
                config.port = unquote(value).parse().ok();
            } else if let Some(value) = without_comment.strip_prefix("api-keys:") {
                let value = value.trim();
                if let Some(inline) = value.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
                    config
                        .api_keys
                        .extend(inline.split(',').map(unquote).filter(|k| !k.is_empty()));
                } else {
                    in_keys = true;
                }
            }
        } else if in_keys && let Some(item) = without_comment.trim_start().strip_prefix('-') {
            let key = item.trim().trim_matches(|c| c == '"' || c == '\'');
            if !key.is_empty() {
                config.api_keys.push(key.to_owned());
            }
        }
    }
    config
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_accounts::AgentAccountsConfig;
    use zuse_providers::claude::COMPUTER_CONNECTION as COMPUTER;

    #[test]
    fn parses_pasted_endpoints() {
        let parse = |s: &str| parse_endpoint(s).unwrap();
        assert_eq!(
            parse("http://127.0.0.1:8317/ sk-1"),
            Endpoint {
                base_url: "http://127.0.0.1:8317".into(),
                api_key: Some("sk-1".into())
            }
        );
        assert_eq!(
            parse("localhost:9000/v1"),
            Endpoint {
                base_url: "http://localhost:9000".into(),
                api_key: None
            }
        );
        assert_eq!(
            parse(
                "export ANTHROPIC_BASE_URL=\"https://proxy.lan:8443\"\nexport ANTHROPIC_AUTH_TOKEN='k3'"
            ),
            Endpoint {
                base_url: "https://proxy.lan:8443".into(),
                api_key: Some("k3".into())
            }
        );
        assert!(parse_endpoint("http://").is_err());
    }

    #[test]
    fn reads_cliproxy_port_and_keys() {
        let raw = "# comment\nport: 8400\nauth-dir: \"~/.cli-proxy-api\"\napi-keys:\n  - \"key-a\"\n  - key-b # trailing\nrouting:\n  strategy: round-robin\n  - not-a-key\n";
        assert_eq!(
            parse_cliproxy_config(raw),
            CliProxyConfig {
                port: Some(8400),
                api_keys: vec!["key-a".into(), "key-b".into()]
            }
        );
        assert_eq!(
            parse_cliproxy_config("api-keys: [\"x\", 'y']\n").api_keys,
            vec!["x".to_string(), "y".to_string()]
        );
    }

    #[tokio::test]
    async fn each_chat_launches_on_its_own_connection() {
        use axum::{Router, http::HeaderMap, http::StatusCode, routing::get};
        let app = Router::new().route(
            "/v1/models",
            get(|headers: HeaderMap| async move {
                match headers.get("x-api-key").and_then(|v| v.to_str().ok()) {
                    Some("html") => return (StatusCode::OK, "<html>Sign in</html>"),
                    Some("json") => return (StatusCode::OK, r#"{"error":"no models here"}"#),
                    Some("empty") => return (StatusCode::OK, r#"{"data":[]}"#),
                    _ => {}
                }
                if headers.get("x-api-key").is_some_and(|v| v == "slow") {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                }
                if headers
                    .get("x-api-key")
                    .is_some_and(|v| v == "good" || v == "slow")
                {
                    (
                        StatusCode::OK,
                        r#"{"data":[{"id":"gpt-5"},{"id":"claude-haiku-4-5-20251001","display_name":"Claude Haiku 4.5"},{"id":"claude-next","display_name":"Claude Next"}]}"#,
                    )
                } else {
                    (StatusCode::UNAUTHORIZED, "{}")
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let dir = tempfile::tempdir().unwrap();
        let config = AgentAccountsConfig::isolated(dir.path());
        let accounts = AgentAccounts::new(config.clone());
        let address = format!("http://127.0.0.1:{port}");
        let set = |key: &str| SetClaudeConnection {
            base_url: Some(address.clone()),
            api_key: Some(key.into()),
            enabled: None,
        };
        let refused = accounts
            .set_claude_connection(set("bad"))
            .await
            .unwrap_err();
        assert!(
            refused.to_string().contains("rejected that key"),
            "{refused}"
        );
        for reply in ["html", "json"] {
            let page = accounts.set_claude_connection(set(reply)).await;
            let page = page.expect_err("a reply that isn't a model list counts as a working proxy");
            assert!(page.to_string().contains("isn't a model list"), "{page}");
        }
        let empty = accounts.set_claude_connection(set("empty")).await.unwrap();
        assert_eq!(empty.health, Some(ProxyHealth::Connected));
        let view = accounts.set_claude_connection(set("good")).await.unwrap();
        assert_eq!(view.health, Some(ProxyHealth::Connected));
        assert!(view.saved && view.has_key && view.enabled);

        let request = |connection: Option<&str>| {
            let mut request: RunRequest = serde_json::from_value(
                serde_json::json!({"prompt":"hi","cwd":"/tmp","sandbox":"read-only"}),
            )
            .unwrap();
            if let Some(connection) = connection {
                request.model_options.insert(
                    zuse_providers::claude::CONNECTION_OPTION.into(),
                    connection.into(),
                );
            }
            request
        };
        let launch = |accounts: &AgentAccounts, connection: Option<&str>| {
            let accounts = accounts.clone();
            let mut request = request(connection);
            async move {
                let stamp = accounts.claude_connection(&request);
                request.model_options.insert(
                    zuse_providers::claude::CONNECTION_OPTION.into(),
                    stamp.clone().into(),
                );
                let env = accounts.claude_launch_environment(Some(&request)).await;
                (stamp, env)
            }
        };

        let (stamp, env) = launch(&accounts, Some(PROXY)).await;
        assert!(stamp.starts_with("proxy-"), "{stamp}");
        let env = env.unwrap().unwrap();
        assert_eq!(env.get("ANTHROPIC_BASE_URL"), Some(address.as_str()));
        assert_eq!(env.get("ANTHROPIC_AUTH_TOKEN"), Some("good"));
        for connection in [Some(DIRECT), None] {
            let (stamp, env) = launch(&accounts, connection).await;
            assert_eq!(stamp, DIRECT);
            assert!(env.unwrap().is_none());
        }
        assert!(
            accounts
                .claude_launch_environment(None)
                .await
                .unwrap()
                .is_none()
        );

        let claude = crate::registry::default_registry()
            .descriptors()
            .into_iter()
            .find(|d| d.id == HarnessId::ClaudeCode)
            .unwrap();
        let entry = accounts.claude_proxy_descriptor(&claude).await.unwrap();
        assert_eq!(entry.id, HarnessId::ClaudeProxy);
        assert!(entry.enabled == Some(true) && entry.signed_in == Some(true));
        assert!(entry.installed == claude.installed && !entry.claude_default);
        let missing = HarnessDescriptor {
            installed: false,
            ..claude.clone()
        };
        let entry = accounts.claude_proxy_descriptor(&missing).await.unwrap();
        assert!(!entry.installed, "the entry runs Claude Code");
        let models = accounts.claude_proxy_models().await.unwrap();
        let named: Vec<(&str, &str)> = models
            .iter()
            .map(|m| (m.id.as_str(), m.label.as_str()))
            .collect();
        assert_eq!(
            named,
            [
                ("claude-haiku-4-5-20251001", "Haiku 4.5"),
                ("gpt-5", "gpt-5"),
                ("claude-next", "claude-next")
            ]
        );

        let (saved, _) = tokio::join!(accounts.set_claude_connection(set("slow")), async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let off = SetClaudeConnection {
                enabled: Some(false),
                ..Default::default()
            };
            accounts.set_claude_connection(off).await.unwrap()
        });
        assert!(!saved.unwrap().enabled);
        let entry = accounts.claude_proxy_descriptor(&claude).await.unwrap();
        assert_eq!(entry.enabled, Some(false));
        let (_, env) = launch(&accounts, Some(PROXY)).await;
        assert_eq!(
            env.unwrap().unwrap().get("ANTHROPIC_AUTH_TOKEN"),
            Some("slow")
        );
        accounts.forget_claude_proxy().await.unwrap();
        let view = accounts.set_claude_connection(set("good")).await.unwrap();
        assert!(view.enabled, "a proxy added after Forget starts On");

        let file = config.root_dir().join("claude-connection.json");
        let mut saved: Value =
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        saved["mode"] = "proxy".into();
        saved["fallback"] = true.into();
        std::fs::write(&file, saved.to_string()).unwrap();
        let upgraded = AgentAccounts::new(config.clone());
        assert_eq!(
            launch(&upgraded, None).await.0,
            DIRECT,
            "Claude Code is the account"
        );
        assert!(
            upgraded
                .claude_proxy_descriptor(&claude)
                .await
                .unwrap()
                .claude_default
        );

        server.abort();
        let _ = server.await;
        let Err(error) = upgraded
            .claude_launch_environment(Some(&request(Some(PROXY))))
            .await
        else {
            panic!("a proxy chat launched without its proxy");
        };
        assert!(error.contains("isn't answering"), "{error}");
        assert!(
            upgraded
                .claude_launch_environment(Some(&request(Some(DIRECT))))
                .await
                .unwrap()
                .is_none()
        );
        let view = upgraded.get_claude_connection().await;
        assert_eq!(view.health, Some(ProxyHealth::Unreachable));
        let entry = upgraded.claude_proxy_descriptor(&claude).await.unwrap();
        assert_eq!(entry.installed, claude.installed);
        assert_eq!(
            entry.signed_in,
            Some(false),
            "a proxy that doesn't answer can't run"
        );

        let view = upgraded.forget_claude_proxy().await.unwrap();
        assert!(!view.saved);
        assert_eq!(launch(&upgraded, None).await.0, DIRECT);
    }

    fn rerun_clean(test: &str, set: &[(&str, &std::ffi::OsStr)]) -> std::process::Output {
        let home = tempfile::tempdir().unwrap();
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = closed.local_addr().unwrap().port();
        drop(closed);
        let proxy = home.path().join(".cli-proxy-api");
        std::fs::create_dir_all(&proxy).unwrap();
        std::fs::write(proxy.join("config.yaml"), format!("port: {port}\n")).unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child.args([
            "--exact",
            &format!("agent_accounts::connection::tests::{test}"),
            "--nocapture",
        ]);
        for (name, _) in std::env::vars_os() {
            let text = name.to_string_lossy();
            if text.starts_with("ANTHROPIC_") || text.starts_with("CLAUDE_") {
                child.env_remove(&name);
            }
        }
        child
            .env("HOME", home.path())
            .env("CLAUDE_CONFIG_DIR", home.path().join(".claude"))
            .envs(set.iter().copied());
        child.output().unwrap()
    }

    fn runs_isolated(test: &str) -> bool {
        if std::env::var_os("ZUSE_ISOLATED_CLAUDE_TEST").is_some() {
            return false;
        }
        let output = rerun_clean(
            test,
            &[("ZUSE_ISOLATED_CLAUDE_TEST", std::ffi::OsStr::new("1"))],
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        true
    }

    #[tokio::test]
    async fn a_fake_cli_test_gets_its_own_claude_setup() {
        if runs_isolated("a_fake_cli_test_gets_its_own_claude_setup") {
            return;
        }
        let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
        assert_eq!(
            std::env::var_os("CLAUDE_CONFIG_DIR").map(std::path::PathBuf::from),
            Some(home.join(".claude")),
            "a Claude folder of its own, inside its own home"
        );
        assert_ne!(
            AgentAccountsConfig::detect(&home)
                .claude_keychain_service
                .as_deref(),
            Some("Claude Code-credentials"),
            "never the developer's own Keychain login"
        );
        let proxy = std::fs::read_to_string(home.join(".cli-proxy-api/config.yaml"))
            .expect("a CLIProxyAPI config of its own");
        let port: u16 = proxy
            .trim()
            .strip_prefix("port: ")
            .unwrap()
            .parse()
            .unwrap();
        assert!(std::net::TcpStream::connect(("127.0.0.1", port)).is_err());
        let dir = tempfile::tempdir().unwrap();
        let accounts = AgentAccounts::new(AgentAccountsConfig::isolated(dir.path()));
        assert_eq!(
            accounts.get_claude_connection().await.base_url,
            None,
            "its CLIProxyAPI discovery finds nothing, whatever runs on this computer"
        );
    }

    #[cfg(unix)]
    #[test]
    fn fake_cli_tests_ignore_the_developers_claude_setup() {
        use std::os::unix::ffi::OsStrExt;
        let developer = tempfile::tempdir().unwrap();
        std::fs::write(developer.path().join("projects"), "").unwrap();
        let tokens = [
            ("a UTF-8 token", std::ffi::OsStr::new("developer-token")),
            (
                "a non-UTF-8 token",
                std::ffi::OsStr::from_bytes(b"developer-\xff"),
            ),
        ];
        let tests = [
            "a_client_runs_on_what_it_names_and_the_computer_decides_the_rest",
            "an_explicit_connection_owns_the_clis_api_choice",
            "every_api_the_cli_runs_on_keeps_claude_code_listed",
        ];
        let mut wrong = Vec::new();
        for (token, value) in tokens {
            for test in tests {
                let output = std::process::Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        &format!("agent_accounts::connection::tests::{test}"),
                        "--nocapture",
                    ])
                    .env_remove("ZUSE_ISOLATED_CLAUDE_TEST")
                    .env("ANTHROPIC_BASE_URL", "http://127.0.0.1:9")
                    .env("ANTHROPIC_AUTH_TOKEN", value)
                    .env("CLAUDE_CONFIG_DIR", developer.path())
                    .output()
                    .unwrap();
                let stdout = String::from_utf8_lossy(&output.stdout);
                if !(output.status.success() && stdout.contains("1 passed")) {
                    wrong.push(format!("{test} with {token}"));
                }
            }
        }
        assert_eq!(wrong, Vec::<String>::new());
        let left = std::fs::read_dir(developer.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<Vec<_>>();
        assert_eq!(left, ["projects"]);
        assert!(
            developer.path().join("projects").is_file(),
            "the developer's Claude folder is left as it was"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_null_account_keeps_the_picked_proxy() {
        use zuse_rpc::RpcService;
        if runs_isolated("a_null_account_keeps_the_picked_proxy") {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let (core, address, server) = fake_claude_behind_a_proxy(dir.path()).await;
        let cwd = dir.path().to_string_lossy().into_owned();
        let options = serde_json::json!({ ACCOUNT_OPTION: null, CONNECTION_OPTION: PROXY });
        let create = serde_json::json!({"op":"createChat","chatId":"chat",
            "deviceId":core.device_id,"cwd":cwd,"config":{"harness":"claude-code",
            "model":"claude-haiku-4-5","modelOptions":options,"sandbox":"workspace-write"}});
        core.rpc_service().handle("Mutate", create).await.unwrap();
        let run = serde_json::json!({"chatId":"chat","command":{"kind":"run","messageId":"m",
            "request":{"prompt":"hi","harness":"claude-code","model":"claude-haiku-4-5",
            "cwd":cwd,"sandbox":"workspace-write","modelOptions":options}}});
        core.rpc_service()
            .handle("QueueCommand", run)
            .await
            .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let launches = loop {
            let log = std::fs::read_to_string(dir.path().join("launches")).unwrap_or_default();
            if log.lines().count() == 1 {
                break log;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the run never launched"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        let stored = core.workspace.chat_config("chat").unwrap().model_options;
        core.shutdown().await;
        server.abort();
        assert_eq!(
            launches.trim(),
            address,
            "a null account leaves the run on its proxy"
        );
        assert_eq!(
            stored,
            *serde_json::json!({ CONNECTION_OPTION: PROXY })
                .as_object()
                .unwrap()
        );
    }

    #[cfg(unix)]
    async fn fake_claude_behind_a_proxy(
        dir: &std::path::Path,
    ) -> (crate::EngineCore, String, tokio::task::JoinHandle<()>) {
        use axum::{Router, routing::get};
        let app = Router::new().route(
            "/v1/models",
            get(|| async { r#"{"data":[{"id":"claude-haiku-4-5"}]}"# }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let launches = dir.join("launches");
        let claude = dir.join("claude");
        std::fs::write(
            &claude,
            format!(
                "#!/bin/sh\ncase \"$*\" in *--version*) echo 2.1.0; exit 0;; *titles*) echo \"${{ANTHROPIC_BASE_URL:-account}}|${{CLAUDE_CONFIG_DIR:-}}\" >> '{}';; *--permission-prompt-tool*) echo \"${{ANTHROPIC_BASE_URL:-account}}\" >> '{}'; echo \"${{CLAUDE_CONFIG_DIR:-}}\" >> '{}'; echo $(env | grep -oE '^(ANTHROPIC|CLAUDE_CODE_USE)_[A-Z_]*' | sort) >> '{}';; esac\nIFS= read -r line\ncase \"$line\" in *zuse-command-probe*) printf '%s\\n' '{}'; exit 0;; esac\nprintf '%s\\n' '{}' '{}'\n",
                dir.join("titles").display(),
                launches.display(),
                dir.join("homes").display(),
                dir.join("switches").display(),
                r#"{"type":"control_response","response":{"subtype":"success","request_id":"zuse-command-probe","response":{"commands":[{"name":"compact","description":"Compact"}]}}}"#,
                r#"{"type":"system","subtype":"init","session_id":"s","model":"m","tools":[]}"#,
                r#"{"type":"result","subtype":"success","session_id":"s","is_error":false,"result":"ok"}"#,
            ),
        )
        .unwrap();
        std::fs::set_permissions(&claude, std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .unwrap();
        let registry = std::sync::Arc::new(crate::registry::HarnessRegistry::new());
        let core = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(dir).unwrap(),
            registry.clone(),
            HarnessId::ClaudeCode,
            None,
        )
        .unwrap();
        registry.register(std::sync::Arc::new(
            zuse_providers::ClaudeHarness::new()
                .with_executable(&claude)
                .with_credentials(std::sync::Arc::new(ClaudeConnections(
                    core.agent_accounts.clone(),
                ))),
        ));
        core.agent_accounts
            .set_claude_connection(SetClaudeConnection {
                base_url: Some(address.clone()),
                ..Default::default()
            })
            .await
            .unwrap();
        (core, address, server)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_chat_keeps_its_connection_whatever_the_client_sends() {
        if runs_isolated("a_chat_keeps_its_connection_whatever_the_client_sends") {
            return;
        }
        use zuse_rpc::RpcService;
        let dir = tempfile::tempdir().unwrap();
        let launches = dir.path().join("launches");
        let (core, address, server) = fake_claude_behind_a_proxy(dir.path()).await;
        let rpc = core.rpc_service();
        let call = |method: &'static str, params: Value| {
            let rpc = rpc.clone();
            async move { rpc.handle(method, params).await.unwrap() }
        };
        let stored = |core: &crate::EngineCore| {
            let config = core.workspace.chat_config("chat").unwrap();
            (
                config.harness,
                config
                    .model_options
                    .get(zuse_providers::claude::CONNECTION_OPTION)
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            )
        };
        let config = |harness: &str, options: Value| {
            serde_json::json!({"harness":harness,"model":"claude-haiku-4-5","reasoning":null,
                "modelOptions":options,"sandbox":"workspace-write","plan":false})
        };
        let cwd = dir.path().to_string_lossy().into_owned();
        let mut sent = 0;
        let mut send = async |method: &'static str, harness: &str| {
            sent += 1;
            let command = serde_json::json!({"kind":"run","messageId":format!("m{sent}"),
                "request":{"prompt":"hi","harness":harness,"model":"claude-haiku-4-5",
                "reasoning":null,"modelOptions":{},"cwd":cwd,"sandbox":"workspace-write",
                "plan":false,"autoApprove":false,"resume":null,"attachments":[]}});
            let params = if method == "RelayCommand" {
                serde_json::json!({"chatId":"chat","entry":{"id":format!("e{sent}"),
                    "issuedAt":crate::now_ms(),"issuedBy":"older-computer","status":"pending",
                    "payload":command}})
            } else {
                serde_json::json!({"chatId":"chat","command":command})
            };
            call(method, params).await;
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            loop {
                let lines = std::fs::read_to_string(&launches).unwrap_or_default();
                if lines.lines().count() == sent && !core.sessions.turn_in_flight("chat") {
                    return lines.lines().last().unwrap().to_owned();
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "run {sent} never launched"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };

        call(
            "Mutate",
            serde_json::json!({"op":"createChat","chatId":"chat","deviceId":core.device_id,
                "cwd":cwd,"config":config("cliproxyapi", serde_json::json!({}))}),
        )
        .await;
        assert_eq!(stored(&core), (HarnessId::ClaudeCode, Some(PROXY.into())));
        let models = async |method: &'static str, params: Value| {
            let zuse_rpc::RpcReply::Value(listed) = call(method, params).await else {
                panic!("{method} streamed");
            };
            listed
                .as_array()
                .unwrap()
                .iter()
                .map(|m| (m["id"].as_str().unwrap().to_owned(), m["hidden"] == true))
                .collect::<Vec<_>>()
        };
        let hide = serde_json::json!({"harness":"cliproxyapi",
            "prefs":{"hidden":["claude-haiku-4-5"],"custom":[{"id":"claude-next"}]}});
        assert_eq!(
            models("SetProviderModels", hide).await,
            [
                ("claude-haiku-4-5".to_owned(), true),
                ("claude-next".to_owned(), false)
            ],
            "CLIProxyAPI lists and keeps its own models"
        );
        let claude = models(
            "ListProviderModels",
            serde_json::json!({"harness":"claude-code"}),
        );
        let claude = claude.await;
        assert!(
            !claude.is_empty() && claude.iter().all(|(_, hidden)| !hidden),
            "hiding a CLIProxyAPI model leaves Claude Code's alone: {claude:?}"
        );
        let picker = serde_json::json!({"harness":"cliproxyapi"});
        let call_models = call("ListModels", picker).await;
        let zuse_rpc::RpcReply::Value(picker) = call_models else {
            panic!("ListModels streamed");
        };
        assert_eq!(
            picker
                .as_array()
                .unwrap()
                .iter()
                .map(|m| &m["id"])
                .collect::<Vec<_>>(),
            ["claude-next"],
            "the picker lists CLIProxyAPI's own models"
        );
        for method in ["ListCommands", "ListSkills"] {
            let listed = async |harness: &str| match call(
                method,
                serde_json::json!({"harness":harness,"chatId":"chat"}),
            )
            .await
            {
                zuse_rpc::RpcReply::Value(listed) => listed,
                _ => panic!("{method} streamed"),
            };
            let claude = listed("claude-code").await;
            assert_eq!(listed("cliproxyapi").await, claude, "{method}");
            if method == "ListCommands" {
                assert_eq!(claude[0]["name"], "compact");
            }
        }
        assert_eq!(send("QueueCommand", "cliproxyapi").await, address);
        assert_eq!(
            send("QueueCommand", "claude-code").await,
            address,
            "a follow-up stays on its proxy"
        );
        assert_eq!(
            send("RelayCommand", "claude-code").await,
            address,
            "a turn relayed from an older computer stays on its proxy"
        );
        call(
            "Mutate",
            serde_json::json!({"op":"setChatConfig","chatId":"chat",
                "config":config("claude-code", serde_json::json!({}))}),
        )
        .await;
        assert_eq!(stored(&core), (HarnessId::ClaudeCode, Some(PROXY.into())));
        call(
            "Mutate",
            serde_json::json!({"op":"setChatConfig","chatId":"chat",
                "config":config("claude-code", serde_json::json!({zuse_providers::claude::CONNECTION_OPTION: DIRECT}))}),
        )
        .await;
        assert_eq!(stored(&core), (HarnessId::ClaudeCode, Some(DIRECT.into())));
        assert_eq!(send("QueueCommand", "claude-code").await, "account");
        assert_eq!(
            send("RelayCommand", "cliproxyapi").await,
            address,
            "a relayed turn naming CLIProxyAPI runs on its proxy"
        );

        core.shutdown().await;
        server.abort();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn turning_cliproxyapi_off_makes_claude_code_the_computers_default() {
        if runs_isolated("turning_cliproxyapi_off_makes_claude_code_the_computers_default") {
            return;
        }
        use zuse_rpc::{RpcReply, RpcService};
        let dir = tempfile::tempdir().unwrap();
        let (core, address, server) = fake_claude_behind_a_proxy(dir.path()).await;
        core.agent_accounts
            .update_connection(|store| store.mode = ClaudeConnectionMode::Proxy)
            .unwrap();
        let rpc = core.rpc_service();
        let tools = zuse_mcp::Tools::new(std::sync::Arc::new(zuse_mcp::Zuse::with_client(
            zuse_rpc::memory_client(rpc.clone()),
            zuse_mcp::Origin::default(),
        )));
        let entry = |reply| match reply {
            RpcReply::Value(rows) => rows
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["id"] == "cliproxyapi")
                .map(|row| (row["claudeDefault"] == true, row["enabled"] == true))
                .unwrap(),
            _ => panic!("the catalog streamed"),
        };
        let cwd = dir.path().to_string_lossy().into_owned();
        let args = serde_json::json!({"device": core.device_id, "cwd": cwd, "prompt": "hi"});
        let on = entry(
            rpc.handle("ListHarnesses", serde_json::json!({}))
                .await
                .unwrap(),
        );
        let proxied = tools.call("create_chat", args.clone()).await.unwrap();
        let toggle = serde_json::json!({"harness": "cliproxyapi", "enabled": false});
        let off = entry(rpc.handle("SetHarnessEnabled", toggle).await.unwrap());
        let direct = tools.call("create_chat", args).await.unwrap();
        let computer = serde_json::json!({ CONNECTION_OPTION: COMPUTER });
        let send = async |chat: &str| {
            let create = serde_json::json!({"op":"createChat","chatId":chat,
                "deviceId":core.device_id,"cwd":cwd,"config":{"harness":"claude-code",
                "model":"claude-haiku-4-5","modelOptions":computer,"sandbox":"workspace-write"}});
            rpc.handle("Mutate", create).await.unwrap();
            let run = serde_json::json!({"chatId":chat,"command":{"kind":"run","messageId":chat,
                "request":{"prompt":"hi","harness":"claude-code","model":"claude-haiku-4-5",
                "cwd":cwd,"sandbox":"workspace-write","modelOptions":computer}}});
            rpc.handle("QueueCommand", run).await.unwrap();
        };
        send("desktop").await;
        let toggle = serde_json::json!({"harness": "cliproxyapi", "enabled": true});
        let back = entry(rpc.handle("SetHarnessEnabled", toggle).await.unwrap());
        send("desktop again").await;
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let launches = loop {
            let log = std::fs::read_to_string(dir.path().join("launches")).unwrap_or_default();
            if log.lines().count() == 4 {
                break log;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the turns never launched"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        let chats = [
            &proxied["chatId"],
            &direct["chatId"],
            &"desktop".into(),
            &"desktop again".into(),
        ];
        let saved = chats.map(|chat| {
            let config = core.workspace.chat_config(chat.as_str().unwrap()).unwrap();
            config.model_options.get(CONNECTION_OPTION).cloned()
        });
        core.shutdown().await;
        server.abort();
        assert_eq!(on, (true, true));
        assert_eq!(
            off,
            (false, false),
            "an entry turned Off is not the computer's Claude default"
        );
        assert_eq!(back, (true, true));
        assert_eq!(
            [&proxied["harness"], &direct["harness"]],
            ["cliproxyapi", "claude-code"]
        );
        assert_eq!(
            saved,
            [
                Some(PROXY.into()),
                Some(DIRECT.into()),
                Some(DIRECT.into()),
                Some(PROXY.into())
            ],
            "a chat left to the computer runs on its setting at send time"
        );
        let mut launches = launches.lines().collect::<Vec<_>>();
        launches.sort();
        let mut expected = vec![address.as_str(), "account", "account", address.as_str()];
        expected.sort();
        assert_eq!(launches, expected);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_client_runs_on_what_it_names_and_the_computer_decides_the_rest() {
        if runs_isolated("a_client_runs_on_what_it_names_and_the_computer_decides_the_rest") {
            return;
        }
        use zuse_rpc::RpcService;
        let dir = tempfile::tempdir().unwrap();
        let (core, address, server) = fake_claude_behind_a_proxy(dir.path()).await;
        core.agent_accounts
            .update_connection(|store| store.mode = ClaudeConnectionMode::Proxy)
            .unwrap();
        let profile = crate::EngineProfile::local(dir.path()).unwrap();
        let token =
            std::fs::read_to_string(profile.store_root().join("zappers/control-token")).unwrap();
        let cwd = dir.path().to_string_lossy();
        let chats = [
            ("sdk", true, true),
            ("mcp", false, true),
            ("unnamed", true, false),
        ];
        for (chat, control, named) in chats {
            let call = async |method: &str, params: Value| {
                let (method, params) = match control {
                    true => (
                        "ControlCall",
                        serde_json::json!({"token":token,"method":method,"params":params}),
                    ),
                    false => (method, params),
                };
                core.rpc_service().handle(method, params).await.unwrap();
            };
            let mut create = serde_json::json!({"op":"createChat","chatId":chat,
                "deviceId":core.device_id,"cwd":cwd,"config":{"harness":"claude-code",
                "model":"claude-haiku-4-5","modelOptions":{},"sandbox":"workspace-write"}});
            let mut request = serde_json::json!({"prompt":"hi","harness":"claude-code",
                "model":"claude-haiku-4-5","cwd":cwd,"sandbox":"workspace-write","modelOptions":{}});
            if !named {
                create.as_object_mut().unwrap().remove("config");
                request.as_object_mut().unwrap().remove("harness");
            }
            call("Mutate", create).await;
            let queued = serde_json::json!({"chatId":chat,"command":{"kind":"run",
                "messageId":chat,"request":request}});
            call("QueueCommand", queued).await;
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let launches = loop {
            let log = std::fs::read_to_string(dir.path().join("launches")).unwrap_or_default();
            if log.lines().count() == chats.len() {
                break log;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the turns never launched"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        let saved = chats.map(|(chat, ..)| {
            let config = core.workspace.chat_config(chat).unwrap();
            config.model_options.get(CONNECTION_OPTION).cloned()
        });
        core.shutdown().await;
        server.abort();
        assert_eq!(
            saved,
            [Some(DIRECT.into()), Some(DIRECT.into()), Some(PROXY.into())],
            "a chat that names Claude Code runs on the device login; one naming nothing on the computer's own"
        );
        let mut launches = launches.lines().collect::<Vec<_>>();
        launches.sort();
        let mut expected = vec!["account", "account", address.as_str()];
        expected.sort();
        assert_eq!(launches, expected);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_turn_sent_from_another_computer_runs_on_the_owners_choice() {
        if runs_isolated("a_turn_sent_from_another_computer_runs_on_the_owners_choice") {
            return;
        }
        use zuse_rpc::RpcService;
        let dir = tempfile::tempdir().unwrap();
        let (here, elsewhere) = (dir.path().join("owner"), dir.path().join("sender"));
        std::fs::create_dir_all(&here).unwrap();
        let (owner, address, server) = fake_claude_behind_a_proxy(&here).await;
        let sender = crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(&elsewhere).unwrap(),
            std::sync::Arc::new(crate::registry::HarnessRegistry::new()),
            HarnessId::Mock,
            None,
        )
        .unwrap();
        let create = serde_json::json!({"op":"createChat","chatId":"chat",
            "deviceId":owner.device_id,"cwd":here});
        sender
            .rpc_service()
            .handle("Mutate", create.clone())
            .await
            .unwrap();
        let mut picked = create;
        picked["config"] = serde_json::json!({"harness":"cliproxyapi","model":"claude-haiku-4-5",
            "sandbox":"workspace-write"});
        owner.rpc_service().handle("Mutate", picked).await.unwrap();
        assert!(sender.workspace.chat_config("chat").is_none());
        let queued = serde_json::json!({"chatId":"chat","command":{"kind":"run","messageId":"m1",
            "request":{"prompt":"hi","harness":"claude-code","model":"claude-haiku-4-5",
            "cwd":here,"sandbox":"workspace-write","modelOptions":{}}}});
        sender
            .rpc_service()
            .handle("QueueCommand", queued.clone())
            .await
            .unwrap();
        let entry = sender
            .doc_host
            .open("chat")
            .unwrap()
            .doc()
            .read_commands()
            .unwrap();
        let entry = serde_json::to_value(&entry[0]).unwrap();
        let relayed = serde_json::json!({"chatId":"chat","entry":entry});
        owner
            .rpc_service()
            .handle("RelayCommand", relayed)
            .await
            .unwrap();
        let launched = async |count: usize| {
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            loop {
                let lines = std::fs::read_to_string(here.join("launches")).unwrap_or_default();
                if lines.lines().count() == count {
                    return lines.lines().last().unwrap().to_owned();
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "the turn never launched"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        assert_eq!(
            launched(1).await,
            address,
            "a turn that names no connection runs on what its owner saved"
        );

        owner
            .agent_accounts
            .update_connection(|store| store.mode = ClaudeConnectionMode::Proxy)
            .unwrap();
        let computer = serde_json::json!({ CONNECTION_OPTION: COMPUTER });
        let plain = serde_json::json!({"op":"createChat","chatId":"plain",
            "deviceId":owner.device_id,"cwd":here,"config":{"harness":"claude-code",
            "model":"claude-haiku-4-5","sandbox":"workspace-write","modelOptions":computer}});
        sender.rpc_service().handle("Mutate", plain).await.unwrap();
        let config = sender.workspace.chat_config("plain").unwrap();
        assert_eq!(
            config.model_options.get(CONNECTION_OPTION),
            Some(&COMPUTER.into()),
            "the computer that sends leaves the connection to the owner"
        );
        owner
            .workspace
            .create_chat_with_parent(
                "plain",
                None,
                Some(&owner.device_id),
                Some(config),
                Some(here.to_string_lossy().into_owned()),
                None,
            )
            .unwrap();
        let mut queued = queued;
        queued["chatId"] = "plain".into();
        queued["command"]["messageId"] = "m2".into();
        queued["command"]["request"]["modelOptions"] = computer;
        sender
            .rpc_service()
            .handle("QueueCommand", queued)
            .await
            .unwrap();
        let entry = sender.doc_host.open("plain").unwrap().doc().read_commands();
        let entry = serde_json::to_value(&entry.unwrap()[0]).unwrap();
        let relayed = serde_json::json!({"chatId":"plain","entry":entry});
        owner
            .rpc_service()
            .handle("RelayCommand", relayed)
            .await
            .unwrap();
        assert_eq!(
            launched(2).await,
            address,
            "a turn left to a proxy-mode owner runs on its proxy"
        );
        let stored = owner.workspace.chat_config("plain").unwrap();
        assert_eq!(
            stored.model_options.get(CONNECTION_OPTION),
            Some(&PROXY.into()),
            "the owner keeps the connection the chat first ran on"
        );
        owner
            .rpc_service()
            .handle("SetClaudeConnection", serde_json::json!({ "forget": true }))
            .await
            .unwrap();
        let followup = serde_json::json!({"chatId":"plain","command":{"kind":"run","messageId":"m3",
            "request":{"prompt":"another turn","harness":"claude-code","model":"claude-haiku-4-5",
            "cwd":here,"sandbox":"workspace-write","modelOptions":{ CONNECTION_OPTION: COMPUTER }}}});
        owner
            .rpc_service()
            .handle("QueueCommand", followup)
            .await
            .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            let entries = owner.doc_host.open("plain").unwrap().doc().read_entries();
            if serde_json::to_string(&entries.unwrap())
                .unwrap()
                .contains(NO_PROXY)
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the turn never failed"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let launches = std::fs::read_to_string(here.join("launches")).unwrap();
        assert_eq!(
            launches.lines().count(),
            2,
            "a proxy chat whose proxy was forgotten never runs on the device login"
        );
        sender.shutdown().await;
        owner.shutdown().await;
        server.abort();
    }

    const API_SWITCHES: [&str; 7] = [
        "CLAUDE_CODE_USE_ANTHROPIC_AWS",
        "CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD",
        "CLAUDE_CODE_USE_BEDROCK",
        "CLAUDE_CODE_USE_FOUNDRY",
        "CLAUDE_CODE_USE_GATEWAY",
        "CLAUDE_CODE_USE_MANTLE",
        "CLAUDE_CODE_USE_VERTEX",
    ];

    #[cfg(unix)]
    #[test]
    fn an_explicit_connection_owns_the_clis_api_choice() {
        let dir = tempfile::tempdir().unwrap();
        let inherited = [
            ("ANTHROPIC_UNIX_SOCKET", "/tmp/another-api.sock"),
            (
                "ANTHROPIC_CUSTOM_HEADERS",
                "X-Api-Key: inherited-device-key",
            ),
        ];
        let mut set = vec![("ZUSE_INHERITED_API_SWITCHES", dir.path().as_os_str())];
        set.extend(API_SWITCHES.map(|switch| (switch, std::ffi::OsStr::new("1"))));
        set.extend(inherited.map(|(name, value)| (name, std::ffi::OsStr::new(value))));
        let output = rerun_clean("runs_with_inherited_api_switches", &set);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let seen = std::fs::read_to_string(dir.path().join("switches")).unwrap();
        let mut device = API_SWITCHES.to_vec();
        device.extend(inherited.map(|(name, _)| name));
        device.sort();
        assert_eq!(
            seen.lines().collect::<Vec<_>>(),
            [
                "ANTHROPIC_AUTH_TOKEN ANTHROPIC_BASE_URL",
                "",
                &device.join(" ")
            ],
            "the proxy and account runs get only their own connection; the device login keeps the user's environment"
        );
    }

    #[test]
    fn every_api_the_cli_runs_on_keeps_claude_code_listed() {
        let mut wrong = Vec::new();
        for switch in std::iter::once(None).chain(API_SWITCHES.map(Some)) {
            let runs = if switch.is_some() { "true" } else { "false" };
            let mut set = vec![("ZUSE_CLAUDE_CODE_RUNS", std::ffi::OsStr::new(runs))];
            set.extend(switch.map(|switch| (switch, std::ffi::OsStr::new("1"))));
            let output = rerun_clean("claude_code_runs_here", &set);
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                stdout.contains("1 passed") || stdout.contains("1 failed"),
                "{switch:?}: {stdout}\n{}",
                String::from_utf8_lossy(&output.stderr)
            );
            if !output.status.success() {
                wrong.push(switch);
            }
        }
        assert_eq!(
            wrong,
            [],
            "with no login, Claude Code counts as runnable exactly when an API switch the CLI runs on is set"
        );
    }

    #[tokio::test]
    async fn claude_code_runs_here() {
        let Ok(expected) = std::env::var("ZUSE_CLAUDE_CODE_RUNS") else {
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let accounts = AgentAccounts::new(AgentAccountsConfig::isolated(dir.path()));
        assert_eq!(
            accounts.login_status().await.get(&HarnessId::ClaudeCode),
            Some(&(expected == "true")),
            "with no login, only an API the CLI runs on makes Claude Code runnable"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn runs_with_inherited_api_switches() {
        use zuse_rpc::RpcService;
        let Some(dir) = std::env::var_os("ZUSE_INHERITED_API_SWITCHES") else {
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        let (core, address, server) = fake_claude_behind_a_proxy(&dir).await;
        let account = "aaaaaaaaaaaaaaaa";
        core.agent_accounts
            .write_slot(
                &serde_json::from_value(serde_json::json!({"id":account,"harness":"claude-code",
                    "accountKey":account,"profile":{"email":"work@example.test","authKind":"oauth"},
                    "credentials":{"token":account},"savedAt":1}))
                .unwrap(),
            )
            .unwrap();
        let cwd = dir.to_string_lossy().into_owned();
        let launched = |file: &str| {
            std::fs::read_to_string(dir.join(file))
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        let runs = [
            ("proxy", serde_json::json!({ CONNECTION_OPTION: PROXY })),
            ("account", serde_json::json!({ ACCOUNT_OPTION: account })),
            ("device", serde_json::json!({ CONNECTION_OPTION: DIRECT })),
        ];
        for (sent, (chat, options)) in runs.iter().enumerate() {
            let create = serde_json::json!({"op":"createChat","chatId":chat,
                "deviceId":core.device_id,"cwd":cwd,"config":{"harness":"claude-code",
                "model":"claude-haiku-4-5","modelOptions":options,"sandbox":"workspace-write"}});
            core.rpc_service().handle("Mutate", create).await.unwrap();
            let run = serde_json::json!({"chatId":chat,"command":{"kind":"run","messageId":chat,
                "request":{"prompt":"hi","harness":"claude-code","model":"claude-haiku-4-5",
                "cwd":cwd,"sandbox":"workspace-write","modelOptions":options}}});
            core.rpc_service()
                .handle("QueueCommand", run)
                .await
                .unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            while launched("switches").len() <= sent {
                assert!(
                    std::time::Instant::now() < deadline,
                    "the {chat} run never launched"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
        let launches = launched("launches");
        let homes = launched("homes");
        core.shutdown().await;
        server.abort();
        assert_eq!(launches, [address.as_str(), "account", "account"]);
        assert!(homes[1].ends_with(&format!("chat-homes/claude-code/{account}")));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_chat_runs_on_its_account_or_its_proxy_never_both() {
        if runs_isolated("a_chat_runs_on_its_account_or_its_proxy_never_both") {
            return;
        }
        use zuse_rpc::RpcService;
        let dir = tempfile::tempdir().unwrap();
        let (core, address, server) = fake_claude_behind_a_proxy(dir.path()).await;
        let account = "aaaaaaaaaaaaaaaa";
        core.agent_accounts
            .write_slot(
                &serde_json::from_value(serde_json::json!({"id":account,"harness":"claude-code",
                    "accountKey":account,"profile":{"email":"work@example.test","authKind":"oauth"},
                    "credentials":{"token":account},"savedAt":1}))
                .unwrap(),
            )
            .unwrap();
        let home = format!("chat-homes/claude-code/{account}");
        let rpc = core.rpc_service();
        let call = |method: &'static str, params: Value| {
            let rpc = rpc.clone();
            async move { rpc.handle(method, params).await.unwrap() }
        };
        let stored = || {
            let options = core.workspace.chat_config("chat").unwrap().model_options;
            let named = |key: &str| options.get(key).and_then(Value::as_str).map(str::to_owned);
            (named(ACCOUNT_OPTION), named(CONNECTION_OPTION))
        };
        let config = |harness: &str, options: Value| {
            serde_json::json!({"op":"setChatConfig","chatId":"chat","config":{"harness":harness,
                "model":"claude-haiku-4-5","reasoning":null,"modelOptions":options,
                "sandbox":"workspace-write","plan":false}})
        };
        let cwd = dir.path().to_string_lossy().into_owned();
        let last = |file: &str| {
            let lines = std::fs::read_to_string(dir.path().join(file)).unwrap_or_default();
            (
                lines.lines().count(),
                lines.lines().last().unwrap_or("").to_owned(),
            )
        };
        let mut sent = 0;
        let mut run = async |harness: &str, options: Value| {
            sent += 1;
            call(
                "QueueCommand",
                serde_json::json!({"chatId":"chat","command":{"kind":"run",
                "messageId":format!("m{sent}"),"request":{"prompt":"hi","harness":harness,
                "model":"claude-haiku-4-5","reasoning":null,"modelOptions":options,"cwd":cwd,
                "sandbox":"workspace-write","plan":false,"autoApprove":false,"resume":null,
                "attachments":[]}}}),
            )
            .await;
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            while last("launches").0 < sent || core.sessions.turn_in_flight("chat") {
                assert!(
                    std::time::Instant::now() < deadline,
                    "run {sent} never launched"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            (last("launches").1, last("homes").1.ends_with(&home))
        };
        let on_account = ("account".to_owned(), true);
        let on_proxy = (address.clone(), false);

        call(
            "Mutate",
            serde_json::json!({"op":"createChat","chatId":"chat","deviceId":core.device_id,"cwd":cwd,
                "config":{"harness":"claude-code","model":"claude-haiku-4-5","reasoning":null,
                "modelOptions":{ACCOUNT_OPTION: account},"sandbox":"workspace-write","plan":false}}),
        )
        .await;
        assert_eq!(
            run("claude-code", serde_json::json!({})).await,
            on_account,
            "a follow-up that names neither keeps the chat's account"
        );
        assert_eq!(
            run("cliproxyapi", serde_json::json!({ACCOUNT_OPTION: account})).await,
            on_proxy,
            "a run on CLIProxyAPI never uses the account"
        );
        call(
            "Mutate",
            config("cliproxyapi", serde_json::json!({ACCOUNT_OPTION: account})),
        )
        .await;
        assert_eq!(
            stored(),
            (None, Some(PROXY.into())),
            "picking CLIProxyAPI leaves the account"
        );
        assert_eq!(run("claude-code", serde_json::json!({})).await, on_proxy);
        call(
            "Mutate",
            config(
                "claude-code",
                serde_json::json!({ACCOUNT_OPTION: account, CONNECTION_OPTION: PROXY}),
            ),
        )
        .await;
        assert_eq!(
            stored(),
            (Some(account.into()), None),
            "an account leaves the proxy"
        );
        assert_eq!(run("claude-code", serde_json::json!({})).await, on_account);
        call(
            "Mutate",
            config(
                "claude-code",
                serde_json::json!({CONNECTION_OPTION: DIRECT}),
            ),
        )
        .await;
        assert_eq!(stored(), (None, Some(DIRECT.into())));
        assert_eq!(
            run("claude-code", serde_json::json!({})).await,
            ("account".to_owned(), false),
            "the CLI's own login uses neither"
        );

        core.shutdown().await;
        server.abort();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_title_runs_on_the_connection_of_the_turn_that_asked_for_it() {
        if runs_isolated("a_title_runs_on_the_connection_of_the_turn_that_asked_for_it") {
            return;
        }
        use zuse_rpc::RpcService;
        let dir = tempfile::tempdir().unwrap();
        let (core, address, server) = fake_claude_behind_a_proxy(dir.path()).await;
        let account = "aaaaaaaaaaaaaaaa";
        core.agent_accounts
            .write_slot(
                &serde_json::from_value(serde_json::json!({"id":account,"harness":"claude-code",
                    "accountKey":account,"profile":{"email":"work@example.test","authKind":"oauth"},
                    "credentials":{"token":account},"savedAt":1}))
                .unwrap(),
            )
            .unwrap();
        let rpc = core.rpc_service();
        let cwd = dir.path().to_string_lossy().into_owned();
        let titles = || {
            std::fs::read_to_string(dir.path().join("titles"))
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        let home = format!("chat-homes/claude-code/{account}");
        let config = std::env::var_os("CLAUDE_CONFIG_DIR").unwrap();
        let ran_on = |line: &str, proxied: bool| {
            if proxied {
                line == format!("{address}|{}", config.to_string_lossy())
            } else {
                line.starts_with("account|") && line.ends_with(&home)
            }
        };
        for (chat, stored, harness, options, proxied) in [
            (
                "account-chat",
                serde_json::json!({ ACCOUNT_OPTION: account }),
                "cliproxyapi",
                serde_json::json!({}),
                true,
            ),
            (
                "proxy-chat",
                serde_json::json!({ CONNECTION_OPTION: PROXY }),
                "claude-code",
                serde_json::json!({ ACCOUNT_OPTION: account }),
                false,
            ),
        ] {
            let before = titles().len();
            rpc.handle(
                "Mutate",
                serde_json::json!({"op":"createChat","chatId":chat,"deviceId":core.device_id,"cwd":cwd,
                    "config":{"harness":"claude-code","model":"claude-haiku-4-5","reasoning":null,
                    "modelOptions":stored,"sandbox":"workspace-write","plan":false}}),
            )
            .await
            .unwrap();
            rpc.handle(
                "QueueCommand",
                serde_json::json!({"chatId":chat,"command":{"kind":"run","messageId":chat,
                "request":{"prompt":"hi","harness":harness,"model":"claude-haiku-4-5","reasoning":null,
                "modelOptions":options,"cwd":cwd,"sandbox":"workspace-write","plan":false,
                "autoApprove":false,"resume":null,"attachments":[]}}}),
            )
            .await
            .unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(30);
            while core.workspace.chat(chat).unwrap().unwrap().title.is_none() {
                assert!(
                    std::time::Instant::now() < deadline,
                    "{chat} was never named"
                );
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            let ran = titles().split_off(before);
            assert!(
                !ran.is_empty() && ran.iter().all(|line| ran_on(line, proxied)),
                "{chat}'s title ran on {ran:?}, not on its turn's connection"
            );
        }

        core.shutdown().await;
        server.abort();
    }

    #[tokio::test]
    async fn chats_from_before_the_proxy_entry_keep_their_proxy() {
        let dir = tempfile::tempdir().unwrap();
        let registry = std::sync::Arc::new(crate::registry::HarnessRegistry::new());
        let start = || {
            let profile = crate::EngineProfile::local(dir.path()).unwrap();
            crate::EngineCore::assemble_with_profile(
                profile,
                registry.clone(),
                HarnessId::ClaudeCode,
                None,
            )
            .unwrap()
        };
        let synced = || {
            crate::EngineCore::assemble_with_identity(
                dir.path(),
                registry.clone(),
                HarnessId::Mock,
                None,
                "org",
                "user",
            )
            .unwrap()
        };
        let create = |core: &crate::EngineCore, chat: &str, options: Value| {
            let config = serde_json::json!({"harness":"claude-code","model":null,
                "reasoning":null,"modelOptions":options,"sandbox":"read-only"});
            core.workspace
                .create_chat_with_parent(
                    chat,
                    None,
                    Some(&core.device_id),
                    Some(serde_json::from_value(config).unwrap()),
                    None,
                    None,
                )
                .unwrap();
        };
        let connection = |core: &crate::EngineCore, chat: &str| {
            let options = core.workspace.chat_config(chat)?.model_options;
            options
                .get(zuse_providers::claude::CONNECTION_OPTION)
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        let core = start();
        create(&core, "before", serde_json::json!({}));
        create(&core, "skewed", serde_json::json!({}));
        core.workspace
            .create_chat_with_parent("unset", None, Some(&core.device_id), None, None, None)
            .unwrap();
        create(
            &core,
            "account",
            serde_json::json!({"zuseClaudeConnection": DIRECT}),
        );
        create(
            &core,
            "saved account",
            serde_json::json!({ACCOUNT_OPTION: "aaaaaaaaaaaaaaaa"}),
        );
        let file = core.agent_accounts.connection_file();
        let device = core.device_id.clone();
        core.shutdown().await;
        drop(core);
        let profile = crate::EngineProfile::local(dir.path()).unwrap();
        let store = zuse_sync::DocsStore::open(profile.store_root()).unwrap();
        let saved = store.load_snapshot(zuse_doc::REGISTRY_DOC_ID).unwrap();
        let mut saved = zuse_doc::RegistryDoc::from_bytes(&saved.unwrap(), &device).unwrap();
        let mut skewed = saved.chat("skewed").unwrap().unwrap();
        skewed.created_at = chrono::Utc::now() + chrono::TimeDelta::hours(1);
        saved.upsert_chat(&skewed).unwrap();
        let saved = saved.to_bytes().unwrap();
        store
            .save_snapshot(zuse_doc::REGISTRY_DOC_ID, &saved)
            .unwrap();
        drop(store);
        let core = synced();
        create(&core, "elsewhere", serde_json::json!({}));
        core.shutdown().await;
        drop(core);
        let legacy = serde_json::json!({"mode":"proxy","proxy":{"baseUrl":"http://127.0.0.1:9"},"fallback":true});
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, legacy.to_string()).unwrap();

        let core = start();
        assert_eq!(connection(&core, "before").as_deref(), Some(PROXY));
        assert_eq!(
            connection(&core, "skewed").as_deref(),
            Some(PROXY),
            "a clock set back since never keeps a chat from before off its proxy"
        );
        assert_eq!(
            connection(&core, "unset").as_deref(),
            Some(PROXY),
            "a chat that never saved its choices keeps the proxy too"
        );
        assert_eq!(connection(&core, "account").as_deref(), Some(DIRECT));
        assert_eq!(
            connection(&core, "saved account"),
            None,
            "a chat on a saved account keeps it"
        );
        create(&core, "after", serde_json::json!({}));
        core.shutdown().await;
        drop(core);
        let core = start();
        assert_eq!(
            connection(&core, "after"),
            None,
            "only chats from before move"
        );
        core.agent_accounts.forget_claude_proxy().await.unwrap();
        core.shutdown().await;
        drop(core);

        let core = synced();
        let store = zuse_sync::DocsStore::open(
            crate::EngineProfile::synced(dir.path(), "org", "user").store_root(),
        )
        .unwrap();
        let saved = store.load_snapshot(zuse_doc::REGISTRY_DOC_ID).unwrap();
        let saved = zuse_doc::RegistryDoc::from_bytes(&saved.unwrap(), "reader").unwrap();
        let elsewhere = saved
            .read_chats()
            .unwrap()
            .into_iter()
            .find(|c| c.id == "elsewhere");
        let options = elsewhere.unwrap().config.unwrap().model_options;
        assert_eq!(
            options.get(CONNECTION_OPTION).and_then(Value::as_str),
            Some(PROXY),
            "the moved chats are on disk before the move is marked done"
        );
        assert_eq!(
            connection(&core, "elsewhere").as_deref(),
            Some(PROXY),
            "every workspace keeps its proxy chats"
        );
        core.shutdown().await;
        drop(core);
        let core = start();
        assert_eq!(connection(&core, "before").as_deref(), Some(PROXY));
        let mut request: RunRequest = serde_json::from_value(
            serde_json::json!({"prompt":"hi","cwd":"/tmp","sandbox":"read-only"}),
        )
        .unwrap();
        request.model_options = core.workspace.chat_config("before").unwrap().model_options;
        assert_ne!(core.agent_accounts.claude_connection(&request), DIRECT);
        let env = core
            .agent_accounts
            .claude_launch_environment(Some(&request))
            .await;
        assert!(
            !matches!(env, Ok(None)),
            "a forgotten proxy's chat never runs on the account"
        );
        core.shutdown().await;
    }

    #[tokio::test]
    async fn a_connection_chosen_elsewhere_outlasts_the_offline_move() {
        let server = zuse_sync::registry::mock_server::MockRegistryServer::start().await;
        let registry = std::sync::Arc::new(crate::registry::HarnessRegistry::new());
        let (elsewhere, here) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let boot = |dir: &std::path::Path, edge: Option<crate::EdgeConfig>| {
            std::fs::write(dir.join("device-id"), "laptop").unwrap();
            crate::EngineCore::assemble_with_identity(
                dir,
                registry.clone(),
                HarnessId::Mock,
                edge,
                "org",
                "user",
            )
            .unwrap()
        };
        let connection = |core: &crate::EngineCore| {
            let config = core.workspace.chat_config("shared")?;
            let named = config.model_options.get(CONNECTION_OPTION)?;
            named.as_str().map(str::to_owned)
        };
        let until = async |what: &str, done: &dyn Fn() -> bool| {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while !done() {
                assert!(std::time::Instant::now() < deadline, "{what}");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };

        let old = boot(elsewhere.path(), None);
        old.workspace.connect_registry_url(&server.url());
        let config = serde_json::json!({"harness":"claude-code","model":null,
            "reasoning":null,"modelOptions":{},"sandbox":"read-only"});
        old.workspace
            .create_chat_with_parent(
                "shared",
                None,
                Some(&old.device_id),
                Some(serde_json::from_value(config).unwrap()),
                None,
                None,
            )
            .unwrap();
        until("the chat never synced", &|| {
            server.row(zuse_doc::KIND_CHATS, "shared").is_some()
        })
        .await;
        let core = boot(here.path(), None);
        core.workspace.connect_registry_url(&server.url());
        until("this computer never got the chat", &|| {
            core.workspace.chat_config("shared").is_some()
        })
        .await;
        let file = core.agent_accounts.connection_file();
        core.shutdown().await;
        drop(core);

        let mut settled = old.workspace.chat_config("shared").unwrap();
        settled
            .model_options
            .insert(CONNECTION_OPTION.into(), DIRECT.into());
        old.workspace.set_chat_config("shared", &settled).unwrap();
        until("the other computer's choice never synced", &|| {
            server
                .row(zuse_doc::KIND_CHATS, "shared")
                .is_some_and(|row| {
                    row.fields
                        .get("config")
                        .is_some_and(|config| config["modelOptions"][CONNECTION_OPTION] == DIRECT)
                })
        })
        .await;
        old.shutdown().await;
        drop(old);

        let legacy = serde_json::json!({"mode":"proxy","proxy":{"baseUrl":"http://127.0.0.1:9"}});
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, legacy.to_string()).unwrap();
        let offline = crate::EdgeConfig::with_static_token("http://127.0.0.1:1", "test");
        let core = boot(here.path(), Some(offline));
        assert_eq!(
            connection(&core).as_deref(),
            Some(PROXY),
            "offline, the chat it has moves to its proxy"
        );
        core.workspace.connect_registry_url(&server.url());
        until(
            "the device login chosen on another computer lost to the offline move",
            &|| connection(&core).as_deref() == Some(DIRECT),
        )
        .await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(connection(&core).as_deref(), Some(DIRECT));
        core.shutdown().await;
    }

    #[tokio::test]
    async fn a_synced_workspace_moves_the_chats_its_first_sync_brings() {
        let server = zuse_sync::registry::mock_server::MockRegistryServer::start().await;
        let registry = std::sync::Arc::new(crate::registry::HarnessRegistry::new());
        let (elsewhere, here) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let boot = |dir: &std::path::Path, edge: Option<crate::EdgeConfig>| {
            std::fs::write(dir.join("device-id"), "laptop").unwrap();
            crate::EngineCore::assemble_with_identity(
                dir,
                registry.clone(),
                HarnessId::Mock,
                edge,
                "org",
                "user",
            )
            .unwrap()
        };
        let create = |core: &crate::EngineCore, chat: &str| {
            let config = serde_json::json!({"harness":"claude-code","model":null,
                "reasoning":null,"modelOptions":{},"sandbox":"read-only"});
            core.workspace
                .create_chat_with_parent(
                    chat,
                    None,
                    Some(&core.device_id),
                    Some(serde_json::from_value(config).unwrap()),
                    None,
                    None,
                )
                .unwrap();
        };
        let connection = |core: &crate::EngineCore, chat: &str| {
            let config = core.workspace.chat_config(chat)?;
            let named = config.model_options.get(CONNECTION_OPTION)?;
            named.as_str().map(str::to_owned)
        };

        let old = boot(elsewhere.path(), None);
        old.workspace.connect_registry_url(&server.url());
        create(&old, "legacy");
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while server.row(zuse_doc::KIND_CHATS, "legacy").is_none() {
            assert!(
                std::time::Instant::now() < deadline,
                "the chat never synced"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        old.shutdown().await;
        drop(old);

        let offline = || {
            Some(crate::EdgeConfig::with_static_token(
                "http://127.0.0.1:1",
                "test",
            ))
        };
        let core = boot(here.path(), offline());
        create(&core, "local");
        let file = core.agent_accounts.connection_file();
        core.shutdown().await;
        drop(core);
        let legacy = serde_json::json!({"mode":"proxy","proxy":{"baseUrl":"http://127.0.0.1:9"}});
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, legacy.to_string()).unwrap();
        let core = boot(here.path(), offline());
        assert_eq!(
            connection(&core, "local").as_deref(),
            Some(PROXY),
            "a computer that can't sync yet moves the chats it already has"
        );
        use zuse_rpc::RpcService;
        for (chat, options) in [
            ("new", serde_json::json!({})),
            (
                "unrouted",
                serde_json::json!({ CONNECTION_OPTION: COMPUTER }),
            ),
        ] {
            let new = serde_json::json!({"op":"createChat","chatId":chat,"deviceId":core.device_id,
                "config":{"harness":"claude-code","model":null,"reasoning":null,
                "modelOptions":options,"sandbox":"read-only"}});
            core.rpc_service().handle("Mutate", new).await.unwrap();
        }
        assert_eq!(
            connection(&core, "unrouted").as_deref(),
            Some(PROXY),
            "a Claude Code chat left to the computer stays on its proxy"
        );
        core.agent_accounts.forget_claude_proxy().await.unwrap();
        core.shutdown().await;
        drop(core);

        let profile = crate::EngineProfile::synced(here.path(), "org", "user");
        let gate = rusqlite::Connection::open(profile.store_root().join("docs.sqlite3"));
        let gate = gate.unwrap();
        gate.execute_batch(
            "CREATE TABLE gate(closed); INSERT INTO gate VALUES (1);
             CREATE TRIGGER gated BEFORE INSERT ON snapshots WHEN EXISTS (SELECT 1 FROM gate)
             BEGIN SELECT RAISE(ABORT, 'the disk is full'); END;",
        )
        .unwrap();
        let core = boot(here.path(), offline());
        gate.execute_batch("DELETE FROM gate;").unwrap();
        core.workspace.connect_registry_url(&server.url());
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while connection(&core, "legacy").is_none() {
            assert!(
                std::time::Instant::now() < deadline,
                "a chat from before the upgrade arrived in the first sync and lost its proxy"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(connection(&core, "legacy").as_deref(), Some(PROXY));
        assert_eq!(
            connection(&core, "new").as_deref(),
            Some(DIRECT),
            "a chat made after the upgrade stays on the account"
        );
        core.shutdown().await;
    }
}
