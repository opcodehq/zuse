//! Model inventory, account affinity and shared native model transport for Zuse.
use crate::model_connections::ModelConnections;
use async_trait::async_trait;
use futures::{StreamExt, future::join_all};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock, Weak},
    time::{Duration, Instant},
};
use tokio::sync::{Mutex as AsyncMutex, broadcast};
use tokio_util::sync::CancellationToken;
pub use zuse_harness::Error;
use zuse_harness::{
    ModelInput, ModelOutput,
    broker::{AccountBroker, BrokerHost, Connection as BrokerConnection},
    transport::{Credential as TransportCredential, ModelTransport, NativeTransport, Route},
};
pub use zuse_model_accounts::{Connection, Credential, Provider};
/// Generous: the ChatGPT list carries each model's instructions (664 KB for 13
/// models in December 2026). Running out of room must never hide a provider.
const INVENTORY_LIMIT: usize = 16 * 1024 * 1024;
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessModel {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_levels: Option<Vec<zuse_protocol::ReasoningLevel>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_window_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_compact_token_limit: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effective_context_window_percent: Option<f64>,
    /// The account's add-on covers this credit model: it uses no credits.
    /// Only the server's list sets it ([`crate::harness_managed`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unlimited: bool,
}
#[derive(Debug, Clone)]
pub struct AccountNotice {
    pub root_id: String,
    pub connection_id: String,
    pub name: String,
    pub switched: bool,
}
#[async_trait]
pub trait Accounts: Send + Sync {
    async fn before_turn(&self) -> Result<(), Error> {
        Ok(())
    }
    async fn access(&self, id: &str) -> Result<ModelAccess, Error> {
        Ok(ModelAccess {
            credential: self.credential(id).await?,
            route: None,
            catalog_url: None,
            headers: Default::default(),
        })
    }
    fn lifetime(&self, _: &str) -> CancellationToken {
        CancellationToken::new()
    }
    async fn list(&self) -> Result<Vec<Connection>, Error>;
    /// The provider refused this connection's credential: get a renewed one
    /// (the server refreshes the sign-in, and marks the connection for
    /// reconnect when it can't). `Ok` when a new credential is ready.
    async fn reauthorize(&self, _id: &str) -> Result<(), Error> {
        Err(Error::AccountsUnavailable)
    }
    async fn credential(&self, _: &str) -> Result<Credential, Error> {
        Err(Error::AccountsUnavailable)
    }
}
#[async_trait]
impl Accounts for ModelConnections {
    fn lifetime(&self, id: &str) -> CancellationToken {
        self.lifetime(id)
    }
    async fn list(&self) -> Result<Vec<Connection>, Error> {
        Ok(self.status().await.connections)
    }
    async fn credential(&self, id: &str) -> Result<Credential, Error> {
        self.credential(id).await.map_err(account_error)
    }
}
pub(super) struct AccountCredential {
    pub(super) connection_id: String,
    pub(super) provider: String,
    pub(super) access_token: String,
    pub(super) authorization_generation: u64,
    pub(super) route: Option<Route>,
}
#[async_trait]
pub(super) trait Wire: Send + Sync {
    async fn request(
        &self,
        input: ModelInput,
        credential: AccountCredential,
    ) -> Result<ModelOutput, Error>;
    async fn close(&self);
}
/// The installed Grok CLI's version: the same executable the Grok harness
/// launches. The probe spawns the CLI once per executable identity, so it
/// runs off the async runtime.
async fn installed_grok_version() -> Option<String> {
    tokio::task::spawn_blocking(|| zuse_providers::AcpHarness::grok().cli_version())
        .await
        .ok()
        .flatten()
}
#[async_trait]
impl Wire for NativeTransport {
    async fn request(
        &self,
        input: ModelInput,
        credential: AccountCredential,
    ) -> Result<ModelOutput, Error> {
        let mut route = match credential.route {
            Some(route) => route,
            None => Route::subscription(&credential.provider)?,
        };
        // The Grok login endpoint requires the CLI's version (HTTP 426 without
        // it). Every Grok login route, on a computer or a desktop, passes here.
        if route.authentication == zuse_harness::transport::Authentication::GrokOauth
            && route.client_version.is_none()
        {
            route.client_version = installed_grok_version().await;
        }
        ModelTransport::request(
            self,
            input,
            TransportCredential {
                connection_id: credential.connection_id,
                access_token: credential.access_token,
                authorization_generation: credential.authorization_generation,
                route,
            },
        )
        .await
    }
    async fn close(&self) {
        ModelTransport::close(self).await;
    }
}
fn account_error(error: zuse_model_accounts::Error) -> Error {
    match error {
        zuse_model_accounts::Error::Cancelled | zuse_model_accounts::Error::Changed => {
            Error::Interrupted
        }
        zuse_model_accounts::Error::Reauthorization | zuse_model_accounts::Error::Verification => {
            Error::Model {
                code: "model_reauthorization_required".into(),
                status: Some(401),
            }
        }
        zuse_model_accounts::Error::RefreshNotAvailable => {
            Error::paused("The provider refresh window has not opened. Retry after it opens.")
        }
        zuse_model_accounts::Error::Unavailable => failure("model_account_unavailable", Some(503)),
        _ => Error::AccountsUnavailable,
    }
}
/// The provider keeps refusing a connection's sign-in: the person has to
/// reconnect it.
pub fn reauthorization_required() -> Error {
    transport::reauthorization_required()
}
fn failure(code: &str, status: Option<u16>) -> Error {
    Error::Model {
        code: code.into(),
        status,
    }
}
fn lock<T>(value: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|e| e.into_inner())
}
fn parse_model(id: &str) -> Result<(Provider, &str), Error> {
    let (provider, model) = id
        .split_once('/')
        .ok_or_else(|| failure("choose_a_zuse_model", None))?;
    if model.is_empty() || model.contains('/') || model.chars().any(char::is_whitespace) {
        return Err(failure("choose_a_zuse_model", None));
    }
    let provider = match provider {
        "chatgpt" => Provider::Chatgpt,
        "supergrok" => Provider::Supergrok,
        _ => return Err(failure("choose_a_zuse_model", None)),
    };
    Ok((provider, model))
}
pub(crate) fn inventory(provider: Provider, body: Value) -> Result<Vec<HarnessModel>, Error> {
    let rows = body["models"]
        .as_array()
        .or_else(|| body["data"].as_array())
        .ok_or_else(|| failure("invalid_model_inventory", None))?;
    if rows.len() > 2048 {
        return Err(failure("invalid_model_inventory", None));
    }
    let mut models = BTreeMap::new();
    for row in rows {
        if row.get("visibility").is_some_and(|v| v != "list")
            || row["hidden"] == true
            || row["metadata"]["hidden"] == true
        {
            continue;
        }
        let Some(id) = row["slug"]
            .as_str()
            .or_else(|| row["id"].as_str())
            .filter(|s| !s.is_empty() && !s.contains('/') && !s.chars().any(char::is_whitespace))
        else {
            continue;
        };
        let lower = id.to_ascii_lowercase();
        if "image video imagine embed voice audio tts whisper transcrib moderation realtime dall-e instruct"
            .split_whitespace()
            .any(|term| lower.contains(term))
            || (provider == Provider::Chatgpt
                && body["data"].is_array()
                && !lower.starts_with("gpt-")
                && !lower.starts_with("chatgpt-")
                && !(lower.starts_with('o')
                    && lower.as_bytes().get(1).is_some_and(u8::is_ascii_digit)))
        {
            continue;
        }
        let positive = |key: &str| {
            row[key]
                .as_u64()
                .filter(|n| *n > 0 && *n <= 9007199254740991)
        };
        let qualified = format!("{}/{id}", provider.as_str());
        models.insert(
            qualified.clone(),
            HarnessModel {
                description: None,
                reasoning_levels: None,
                id: qualified,
                label: row["display_name"]
                    .as_str()
                    .unwrap_or(id)
                    .chars()
                    .take(512)
                    .collect(),
                context_window_tokens: positive("context_window")
                    .or_else(|| positive("max_context_window")),
                auto_compact_token_limit: positive("auto_compact_token_limit"),
                effective_context_window_percent: row["effective_context_window_percent"]
                    .as_f64()
                    .filter(|n| n.is_finite() && *n > 0. && *n <= 100.),
                unlimited: false,
            },
        );
    }
    Ok(models.into_values().collect())
}
#[derive(Default)]
struct Cached {
    value: Option<Vec<HarnessModel>>,
    loaded: Option<Instant>,
    error_until: Option<Instant>,
}
struct CacheSlot {
    value: Arc<AsyncMutex<Cached>>,
    used: Instant,
}
struct Transport {
    api: crate::harness_api::ApiModels,
    accounts: Arc<dyn Accounts>,
    wire: Arc<dyn Wire>,
    http: reqwest::Client,
    endpoints: [String; 2],
    caches: Mutex<HashMap<String, CacheSlot>>,
    versions: Mutex<HashMap<String, (u64, bool)>>,
    /// Why each provider's model list last failed to load (`chatgpt` →
    /// code), cleared when it loads. A turn on a missing model names it.
    failures: Mutex<HashMap<&'static str, String>>,
    names: Mutex<HashMap<String, String>>,
    broker: OnceLock<Weak<AccountBroker>>,
    notices: broadcast::Sender<AccountNotice>,
    stop: CancellationToken,
    local: OnceLock<crate::harness_local::LocalModels>,
    workspace: OnceLock<crate::workspace_models::WorkspaceModels>,
    policy: OnceLock<zuse_policy::Policy>,
    /// A cloud computer's credit models ([`HarnessModels::set_hosted_managed_inference`]).
    managed: OnceLock<crate::harness_managed::ManagedModels>,
    /// The user's own computer's Unlimited models, on the account's add-on.
    unlimited: OnceLock<crate::harness_managed::ManagedModels>,
    hosted: OnceLock<HarnessModels>,
}
/// Hosted engines acquire short-lived inference credentials on demand.
#[async_trait::async_trait]
pub trait ManagedInferenceCredentials: Send + Sync {
    async fn token(&self) -> Option<zeroize::Zeroizing<String>>;
    /// The selected organization a member's session works in; `None` for a
    /// personal workspace and for a cloud computer's grant.
    fn workspace(&self) -> Option<String> {
        None
    }
}

#[derive(Clone)]
pub struct HarnessModels {
    transport: Arc<Transport>,
    broker: Arc<AccountBroker>,
}
impl HarnessModels {
    pub fn new(accounts: ModelConnections, directory: PathBuf) -> Result<Self, Error> {
        let transport = NativeTransport::new()?;
        let keys = crate::harness_vendors::ApiKeys::open(directory.join("api-keys.json"));
        let custom = crate::harness_endpoints::CustomEndpoints::open(&directory);
        let workspace = accounts.workspace_models();
        let member = accounts.member_session();
        let result = Self::configured_api(
            crate::harness_api::ApiModels::load(&directory.join("providers.json"), keys, custom)?,
            Arc::new(accounts),
            Arc::new(transport),
            [
                "https://api.openai.com/v1/models".into(),
                "https://api.x.ai/v1/models".into(),
            ],
        )?;
        if let Some(workspace) = workspace {
            let _ = result.transport.workspace.set(workspace);
        }
        match crate::harness_managed::ManagedModels::local(
            crate::api_origins::from_env().cloud,
            Arc::new(member),
            result.transport.stop.clone(),
        ) {
            Ok(unlimited) => {
                let _ = result.transport.unlimited.set(unlimited);
            }
            Err(error) => tracing::warn!(%error, "Unlimited models unavailable on this computer"),
        }
        Ok(result)
    }
    #[cfg(test)]
    pub(crate) fn configured(
        accounts: Arc<dyn Accounts>,
        wire: Arc<dyn Wire>,
        endpoints: [String; 2],
    ) -> Result<Self, Error> {
        Self::configured_api(Default::default(), accounts, wire, endpoints)
    }
    fn configured_api(
        api: crate::harness_api::ApiModels,
        accounts: Arc<dyn Accounts>,
        wire: Arc<dyn Wire>,
        endpoints: [String; 2],
    ) -> Result<Self, Error> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|_| failure("model_inventory_unavailable", None))?;
        let transport = Arc::new(Transport {
            api,
            accounts,
            wire,
            http,
            endpoints,
            caches: Mutex::new(HashMap::new()),
            versions: Mutex::new(HashMap::new()),
            failures: Mutex::new(HashMap::new()),
            names: Mutex::new(HashMap::new()),
            broker: OnceLock::new(),
            notices: broadcast::channel(128).0,
            stop: CancellationToken::new(),
            local: OnceLock::new(),
            workspace: OnceLock::new(),
            policy: OnceLock::new(),
            managed: OnceLock::new(),
            unlimited: OnceLock::new(),
            hosted: OnceLock::new(),
        });
        let broker = Arc::new(AccountBroker::new(transport.clone()));
        let _ = transport.broker.set(Arc::downgrade(&broker));
        Ok(Self { transport, broker })
    }
    pub fn with_policy(self, policy: zuse_policy::Policy) -> Self {
        let _ = self.transport.policy.set(policy);
        self
    }
    pub fn with_local(
        self,
        accounts: crate::agent_accounts::AgentAccounts,
        registry: Weak<crate::registry::HarnessRegistry>,
    ) -> Self {
        let _ = self
            .transport
            .local
            .set(crate::harness_local::LocalModels::new(accounts, registry));
        self
    }
    /// Whether this engine can run any `managed/` model: every credit model
    /// on a cloud computer, the Unlimited ones on the user's own computer.
    pub(crate) fn supports_managed_inference(&self) -> bool {
        self.transport.managed_models().is_some()
    }

    pub fn set_hosted_managed_inference(
        &self,
        computer: String,
        origin: String,
        credentials: Arc<dyn ManagedInferenceCredentials>,
        cancel: CancellationToken,
    ) -> Result<(), Error> {
        let managed =
            crate::harness_managed::ManagedModels::new(computer, origin, credentials, cancel)?;
        self.transport
            .managed
            .set(managed)
            .map_err(|_| Error::paused("Managed inference is already configured."))
    }
    pub(crate) fn api_keys(&self) -> crate::harness_vendors::ApiKeys {
        self.transport.api.keys()
    }
    pub(crate) fn custom_endpoints(&self) -> crate::harness_endpoints::CustomEndpoints {
        self.transport.api.custom()
    }
    pub fn install_hosted(&self, accounts: Arc<dyn Accounts>) -> Result<(), Error> {
        let models = Self::configured_api(
            Default::default(),
            accounts,
            Arc::new(NativeTransport::new()?),
            [
                "https://api.openai.com/v1/models".into(),
                "https://api.x.ai/v1/models".into(),
            ],
        )?;
        self.transport
            .hosted
            .set(models)
            .map_err(|_| Error::AccountsUnavailable)
    }
    pub fn invalidate_catalog(&self) {
        let models = self.transport.hosted.get().unwrap_or(self);
        lock(&models.transport.caches).clear();
    }
    pub fn subscribe(&self) -> broadcast::Receiver<AccountNotice> {
        if let Some(hosted) = self.transport.hosted.get() {
            return hosted.subscribe();
        }
        self.transport.notices.subscribe()
    }
    /// Why the model list of `model`'s provider (`chatgpt/…`) last failed to
    /// load on this computer, if its latest read failed.
    pub fn catalog_failure(&self, model: &str) -> Option<String> {
        let models = self.transport.hosted.get().unwrap_or(self);
        let provider = model.split_once('/')?.0;
        lock(&models.transport.failures).get(provider).cloned()
    }
    pub fn remove_root(&self, id: &str) {
        if let Some(hosted) = self.transport.hosted.get() {
            hosted.remove_root(id);
        }
        self.broker.remove_root(id);
    }
    /// Nothing here may outlast `cancel`, the sign-in check first of all: a
    /// turn waits for this list before its agent can hear a Stop.
    pub async fn models(
        &self,
        force: bool,
        cancel: &CancellationToken,
    ) -> Result<Vec<HarnessModel>, Error> {
        tokio::select! {
            biased;
            _ = self.transport.stop.cancelled() => Err(Error::Interrupted),
            _ = cancel.cancelled() => Err(Error::Interrupted),
            models = self.read_models(force, cancel) => models,
        }
    }
    async fn read_models(
        &self,
        force: bool,
        cancel: &CancellationToken,
    ) -> Result<Vec<HarnessModel>, Error> {
        if let Some(hosted) = self.transport.hosted.get() {
            // Credit models sit beside the hosted subscription models: a
            // computer can run both, and `request` routes each to its own
            // transport, so the list must offer both.
            let mut models = Box::pin(hosted.models(force, cancel)).await?;
            if let Some(managed) = self.transport.managed.get() {
                models.extend(managed.models(force).await);
            }
            return Ok(models);
        }
        self.transport.accounts.before_turn().await?;
        if force {
            self.invalidate_catalog();
        }
        let collect = async {
            if let Some(managed) = self.transport.managed.get() {
                return Ok(managed.models(force).await);
            }
            let mut local = match self.transport.local.get() {
                Some(local) => local.models(force).await,
                None => vec![],
            };
            if let Some(workspace) = self.transport.workspace.get() {
                local.extend(workspace.models().await.unwrap_or_default());
            }
            // A slow server never holds up the rest of the list.
            if let Some(unlimited) = self.transport.unlimited.get()
                && let Ok(models) =
                    tokio::time::timeout(Duration::from_secs(3), unlimited.models(force)).await
            {
                local.extend(models);
            }
            let rows = self.transport.sync().await?;
            let candidates = rows.iter().filter(|c| c.authorized).collect::<Vec<_>>();
            if candidates.is_empty() {
                let mut models = self.transport.api.models();
                models.extend(local);
                models.sort_by(|a, b| a.id.cmp(&b.id));
                return Ok(models);
            }
            let inventories = join_all(candidates.into_iter().map(|connection| async move {
                (connection, self.transport.models(connection).await)
            }))
            .await;
            let mut result = BTreeMap::new();
            let mut succeeded = false;
            let mut failures = HashMap::new();
            for (connection, inventory) in inventories {
                match inventory {
                    Ok(models) => {
                        succeeded = true;
                        failures.insert(connection.provider.as_str(), None);
                        for model in models {
                            result.entry(model.id.clone()).or_insert(model);
                        }
                    }
                    // Another connection's models still list, so this one's
                    // are simply absent: say so, or a turn on one of them
                    // fails as "model unavailable" with nothing to go on.
                    Err(error) => {
                        tracing::warn!(
                            provider = connection.provider.as_str(),
                            ?error,
                            "Model inventory unavailable for a connection"
                        );
                        let code = match &error {
                            Error::Model {
                                code,
                                status: Some(status),
                            } => format!("{code}, HTTP {status}"),
                            Error::Model { code, status: None } => code.clone(),
                            other => other.to_string(),
                        };
                        failures
                            .entry(connection.provider.as_str())
                            .or_insert(Some(code));
                    }
                }
            }
            // A provider loads when any of its connections did.
            {
                let mut recorded = lock(&self.transport.failures);
                for (provider, failure) in failures {
                    match failure {
                        Some(code) => recorded.insert(provider, code),
                        None => recorded.remove(provider),
                    };
                }
            }
            if !succeeded && local.is_empty() && self.transport.api.models().is_empty() {
                return Err(failure("model_inventory_unavailable", None));
            }
            for model in local.into_iter().chain(self.transport.api.models()) {
                result.insert(model.id.clone(), model);
            }
            Ok(result.into_values().collect())
        };
        let models: Vec<HarnessModel> = collect.await?;
        if let Some(workspace) = self.transport.workspace.get() {
            let policy = workspace.policy().await?;
            Ok(models
                .into_iter()
                .filter(|model| {
                    crate::workspace_models::WorkspaceModels::policy_allows(
                        &policy,
                        &model.id,
                        model.id.starts_with("api/")
                            && !self.transport.api.is_subscription(&model.id),
                    )
                })
                .collect())
        } else {
            Ok(models)
        }
    }
    pub async fn request(&self, input: ModelInput) -> Result<ModelOutput, Error> {
        if !input.model.starts_with("managed/")
            && let Some(hosted) = self.transport.hosted.get()
        {
            return Box::pin(hosted.request(input)).await;
        }
        if input.model.starts_with("managed/") && !self.supports_managed_inference() {
            return Err(Error::paused(CLOUD_INFERENCE_REQUIRED));
        }
        tokio::select! {biased;_=self.transport.stop.cancelled()=>Err(Error::Interrupted),result=self.broker.request(input)=>result}
    }
    pub async fn shutdown(&self) {
        if let Some(hosted) = self.transport.hosted.get() {
            Box::pin(hosted.shutdown()).await;
        }
        self.transport.stop.cancel();
        self.transport.wire.close().await;
        lock(&self.transport.caches).clear();
    }
}
mod transport;

pub(crate) const CLOUD_INFERENCE_REQUIRED: &str =
    "Zuse credit models run on cloud computers. Start a Cloud chat or choose a local model.";

#[cfg(test)]
mod tests;

/// Provider credentials remain in memory. Catalog and inference share the route.
pub struct ModelAccess {
    pub credential: Credential,
    pub route: Option<Route>,
    pub catalog_url: Option<String>,
    pub headers: reqwest::header::HeaderMap,
}
impl ModelAccess {
    pub fn cli(
        provider: &str,
        token: String,
        api_key: bool,
        proxy: Option<&str>,
        account: Option<&str>,
    ) -> Result<Self, Error> {
        use zuse_harness::transport::{Authentication, Protocol};
        let kind = match provider {
            "codex" => Provider::Chatgpt,
            "grok" => Provider::Supergrok,
            _ => return Err(Error::AccountsUnavailable),
        };
        let mut route = Route::subscription(kind.as_str())?;
        let (base, operation, auth) = match (provider, api_key) {
            ("codex", false) => (
                "https://chatgpt.com/backend-api/codex",
                "responses",
                Authentication::CodexOauth,
            ),
            ("codex", true) => (
                "https://api.openai.com/v1",
                "responses",
                Authentication::Bearer,
            ),
            ("grok", false) => (
                "https://cli-chat-proxy.grok.com/v1",
                "chat/completions",
                Authentication::GrokOauth,
            ),
            _ => (
                "https://api.x.ai/v1",
                "chat/completions",
                Authentication::Bearer,
            ),
        };
        let base = proxy.unwrap_or(base).trim_end_matches('/');
        route.endpoint = format!("{base}/{operation}");
        route.protocol = if provider == "codex" {
            Protocol::Responses
        } else {
            Protocol::ChatCompletions
        };
        route.authentication = if proxy.is_some() {
            Authentication::Bearer
        } else {
            auth
        };
        route.subscription = !api_key && proxy.is_none();
        route.tool_namespace = None;
        let mut headers = reqwest::header::HeaderMap::new();
        if !api_key && proxy.is_none() {
            if provider == "grok" {
                headers.insert("x-xai-token-auth", "xai-grok-cli".parse().unwrap());
            }
            if let Some(account) = account {
                headers.insert(
                    if provider == "codex" {
                        "chatgpt-account-id"
                    } else {
                        "x-userid"
                    },
                    account.parse().map_err(|_| Error::AccountsUnavailable)?,
                );
            }
        }
        let suffix = if provider == "codex" && !api_key && proxy.is_none() {
            "models?client_version=0.177.1"
        } else {
            "models"
        };
        Ok(Self {
            credential: Credential {
                connection_id: provider.into(),
                provider: kind,
                access_token: token,
            },
            catalog_url: Some(format!("{base}/{suffix}")),
            headers,
            route: Some(route),
        })
    }
    pub fn connection(&self) -> Connection {
        use sha2::Digest;
        Connection {
            provider: self.credential.provider,
            storage: "hosted".into(),
            id: self.credential.connection_id.clone(),
            client_id: String::new(),
            name: self.credential.connection_id.clone(),
            email: None,
            created_at: 0,
            preferred: true,
            authorized: true,
            status: zuse_model_accounts::ConnectionState::Connected,
            plan_notice_seen: true,
            authorization_generation: u64::from_be_bytes(
                sha2::Sha256::digest(self.credential.access_token.as_bytes())[..8]
                    .try_into()
                    .unwrap(),
            ),
        }
    }
}
pub async fn discover(
    http: &reqwest::Client,
    access: &ModelAccess,
    default_url: &str,
) -> Result<Vec<HarnessModel>, Error> {
    let response = http
        .get(access.catalog_url.as_deref().unwrap_or(default_url))
        .bearer_auth(&access.credential.access_token)
        .headers(access.headers.clone())
        .send()
        .await
        .map_err(|_| failure("model_inventory_unavailable", None))?;
    if !response.status().is_success() {
        return Err(failure(
            "model_inventory_unavailable",
            Some(response.status().as_u16()),
        ));
    }
    let mut bytes = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| failure("model_inventory_unavailable", None))?;
        if bytes.len() + chunk.len() > INVENTORY_LIMIT {
            return Err(failure("invalid_model_inventory", None));
        }
        bytes.extend_from_slice(&chunk);
    }
    inventory(
        access.credential.provider,
        serde_json::from_slice(&bytes).map_err(|_| failure("invalid_model_inventory", None))?,
    )
}
