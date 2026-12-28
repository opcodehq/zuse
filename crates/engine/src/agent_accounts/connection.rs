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
    secret_reference::{SecretProblem, saved_form, shown},
};
use zuse_providers::claude::{
    CONNECTION_OPTION, DIRECT_CONNECTION as DIRECT, PROXY_CONNECTION as PROXY, asks_computer,
    connection_options,
};
use zuse_providers::credentials::ACCOUNT_OPTION;
use zuse_providers::onepassword;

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

pub(super) fn proxied(request: &RunRequest) -> bool {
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

    async fn environment(
        &self,
    ) -> Result<zuse_providers::credentials::ChildEnvironment, SecretProblem> {
        let key = self.key().await?;
        Ok(zuse_providers::credentials::ChildEnvironment::new(
            "ANTHROPIC_BASE_URL",
            Zeroizing::new(self.base_url.clone()),
        )
        .and(
            "ANTHROPIC_AUTH_TOKEN",
            key.unwrap_or_else(|| Zeroizing::new(NO_KEY.into())),
        ))
    }

    /// The key itself, read from 1Password when a reference is saved.
    async fn key(&self) -> Result<Option<Zeroizing<String>>, SecretProblem> {
        match &self.api_key {
            Some(key) => onepassword::resolve_key(key).await.map(Some),
            None => Ok(None),
        }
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
        let environment = proxy.environment().await;
        environment.map(Some).map_err(|problem| problem.to_string())
    }

    /// The proxy in use, with its health checked.
    pub async fn get_claude_connection(&self) -> ClaudeConnection {
        let (proxy, store) = self.claude_proxy().await;
        let mut view = ClaudeConnection {
            mode: store.mode,
            base_url: proxy.as_ref().map(|p| p.base_url.clone()),
            has_key: proxy.as_ref().is_some_and(|p| p.api_key.is_some()),
            secret_reference: proxy.as_ref().and_then(|p| shown(p.api_key.as_deref()?)),
            saved: store.proxy.is_some(),
            enabled: !store.hidden,
            health: None,
            message: None,
        };
        if let Some(proxy) = &proxy {
            let (health, message) = match self.look_at_endpoint(proxy).await {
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
                Some(key) => {
                    let key = saved_form(key).map_err(|p| EngineError::Other(p.to_string()))?;
                    endpoint.api_key = Some(key);
                }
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
                // Turning on the proxy found running here saves it.
                if enabled && proxy.is_none() && store.proxy.is_none() {
                    store.proxy = store.found.clone();
                }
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
        let working = self.look_at_endpoint(proxy.as_ref()?).await;
        Some(HarnessDescriptor {
            id: HarnessId::ClaudeProxy,
            name: "CLIProxyAPI".into(),
            can_install: false,
            // One found running here stays off until it is turned on in
            // Settings, which saves it.
            enabled: Some(!store.hidden && store.proxy.is_some()),
            signed_in: Some(working.is_ok_and(|has_models| has_models)),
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
        let models = zuse_providers::claude::proxy_models(&listing);
        if models.is_empty() {
            return Err(EngineError::Other(
                "CLIProxyAPI is running, but no accounts are connected to it yet. Sign in to one in CLIProxyAPI."
                    .into(),
            ));
        }
        Ok(models)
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

    /// Whether the proxy has models to run. One without any has no accounts
    /// behind it yet. Nobody asked for this look, so 1Password must not ask
    /// for approval: a key that isn't at hand only gets the address checked.
    async fn look_at_endpoint(&self, endpoint: &Endpoint) -> Result<bool, Check> {
        if endpoint.api_key.as_deref().is_none_or(onepassword::at_hand) {
            let listing = self.check_endpoint(endpoint).await?;
            return Ok(listing["data"].as_array().is_some_and(|m| !m.is_empty()));
        }
        if accepts_connections(endpoint).await {
            return Ok(true);
        }
        Err(Check::Unreachable(endpoint.not_answering()))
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
        let key = endpoint.key().await;
        if let Some(key) = key.map_err(|p| Check::Rejected(p.to_string()))? {
            request = request
                .header("x-api-key", key.as_str())
                .bearer_auth(key.as_str());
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
            crate::EngineCore::assemble_with_profile(
                crate::EngineProfile::legacy_personal(dir.path(), "user"),
                registry.clone(),
                HarnessId::Mock,
                None,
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
            crate::EngineProfile::legacy_personal(dir.path(), "user").store_root(),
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
}
