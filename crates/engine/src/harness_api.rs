//! Explicit API routes, independent of subscription authorization: entries from
//! `providers.json` plus the built-in Kimi and GLM key connections.
use crate::{
    harness_endpoints::CustomEndpoints,
    harness_models::HarnessModel,
    harness_vendors::{self, ApiKeys},
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{collections::HashSet, path::Path};
use zeroize::Zeroizing;
use zuse_harness::{
    Error,
    transport::{Authentication, Capabilities, Credential, Protocol, Route},
};
use zuse_providers::onepassword;
#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ApiModels {
    #[serde(default)]
    connections: Vec<ApiConnection>,
    #[serde(skip)]
    keys: ApiKeys,
    #[serde(skip)]
    custom: CustomEndpoints,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ApiConnection {
    id: String,
    protocol: Protocol,
    endpoint: String,
    #[serde(alias = "apiKeyEnv")]
    credential_env: String,
    #[serde(default)]
    authentication: Authentication,
    #[serde(default)]
    betas: Vec<String>,
    #[serde(default)]
    subscription: bool,
    capabilities: Capabilities,
    #[serde(default = "output_limit")]
    max_output_tokens: u32,
    models: Vec<ApiModel>,
    #[serde(default)]
    tool_namespace: Option<String>,
    #[serde(default)]
    include_encrypted_reasoning: bool,
    #[serde(default)]
    allowed_reasoning: Option<Vec<String>>,
    /// Built-in vendor connection: a saved key comes before the variable.
    #[serde(skip)]
    vendor: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ApiModel {
    id: String,
    label: String,
    context_window_tokens: u64,
    #[serde(skip)]
    images: Option<bool>,
}
fn output_limit() -> u32 {
    16384
}
fn error() -> Error {
    Error::paused("Invalid harness API configuration. Check harness/providers.json.")
}
impl ApiModels {
    pub(crate) fn is_subscription(&self, model: &str) -> bool {
        model
            .strip_prefix("api/")
            .and_then(|s| s.split_once('/'))
            .and_then(|(id, _)| self.connections.iter().find(|c| c.id == id))
            .is_some_and(|c| c.subscription)
    }
    /// Configured connections keep their ids; a built-in connection is added
    /// for every vendor whose id the configuration does not already use.
    pub fn load(path: &Path, keys: ApiKeys, custom: CustomEndpoints) -> Result<Self, Error> {
        let mut config = Self::configured(path)?;
        for vendor in harness_vendors::VENDORS {
            if config.connections.iter().any(|c| c.id == vendor.id) {
                continue;
            }
            config.connections.push(ApiConnection {
                id: vendor.id.into(),
                protocol: vendor.protocol,
                endpoint: vendor.endpoint.into(),
                credential_env: vendor.credential_env.into(),
                authentication: vendor.authentication,
                betas: vec![],
                subscription: vendor.subscription,
                capabilities: Capabilities {
                    images: true,
                    tools: true,
                    reasoning: true,
                    prompt_cache: true,
                },
                max_output_tokens: harness_vendors::MAX_OUTPUT_TOKENS,
                models: vendor
                    .models
                    .iter()
                    .map(|m| ApiModel {
                        id: m.id.into(),
                        label: m.label.into(),
                        context_window_tokens: m.context_window_tokens,
                        images: Some(m.images),
                    })
                    .collect(),
                tool_namespace: None,
                include_encrypted_reasoning: false,
                allowed_reasoning: None,
                vendor: true,
            });
        }
        config.keys = keys;
        config.custom = custom;
        Ok(config)
    }
    pub fn keys(&self) -> ApiKeys {
        self.keys.clone()
    }
    pub fn custom(&self) -> CustomEndpoints {
        self.custom.clone()
    }
    fn configured(path: &Path) -> Result<Self, Error> {
        let data = match std::fs::read(path) {
            Ok(data) => data,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(_) => return Err(error()),
        };
        if data.len() > 1024 * 1024 {
            return Err(error());
        }
        let config: Self = serde_json::from_slice(&data).map_err(|_| error())?;
        let mut ids = HashSet::new();
        if config.connections.len() > 128 {
            return Err(error());
        }
        for c in &config.connections {
            if c.id.is_empty()
                || c.id.len() > 64
                || !c
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                || !ids.insert(&c.id)
                || c.models.len() > 2048
                || c.max_output_tokens == 0
                || c.max_output_tokens > 1_000_000
            {
                return Err(error());
            }
            let url = reqwest::Url::parse(&c.endpoint.replace("{model}", "model"))
                .map_err(|_| error())?;
            if url.scheme() != "https"
                || !url.username().is_empty()
                || url.password().is_some()
                || url.fragment().is_some()
            {
                return Err(error());
            }
            if c.credential_env.is_empty()
                || !c
                    .credential_env
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                return Err(error());
            }
            Route {
                endpoint: c.endpoint.clone(),
                protocol: c.protocol,
                subscription: c.subscription,
                authentication: c.authentication,
                betas: c.betas.clone(),
                capabilities: c.capabilities.clone(),
                max_output_tokens: c.max_output_tokens,
                allowed_reasoning: c.allowed_reasoning.clone(),
                tool_namespace: c.tool_namespace.clone(),
                include_encrypted_reasoning: c.include_encrypted_reasoning,
                websocket: false,
                client_version: None,
            }
            .validate_authentication()
            .map_err(|_| error())?;
            let mut models = HashSet::new();
            for model in &c.models {
                if model.id.is_empty()
                    || model.id.len() > 256
                    || model.id.chars().any(char::is_whitespace)
                    || !models.insert(&model.id)
                    || model.context_window_tokens == 0
                {
                    return Err(error());
                }
            }
        }
        Ok(config)
    }
    fn key(&self, c: &ApiConnection) -> Option<Zeroizing<String>> {
        if c.vendor
            && let Some(key) = harness_vendors::vendor(&c.id).and_then(|v| self.keys.key(v))
        {
            return Some(key);
        }
        std::env::var(&c.credential_env)
            .ok()
            .filter(|s| !s.is_empty())
            .map(Zeroizing::new)
    }
    pub fn models(&self) -> Vec<HarnessModel> {
        let mut models: Vec<HarnessModel> = self
            .connections
            .iter()
            .filter(|c| self.key(c).is_some())
            .flat_map(|c| {
                c.models.iter().map(|m| HarnessModel {
                    description: None,
                    reasoning_levels: None,
                    id: format!("api/{}/{}", c.id, m.id),
                    label: m.label.clone(),
                    context_window_tokens: Some(m.context_window_tokens),
                    auto_compact_token_limit: None,
                    effective_context_window_percent: None,
                    unlimited: false,
                })
            })
            .collect();
        models.extend(self.custom.models());
        models
    }
    pub fn connection(&self, model: &str) -> Result<String, Error> {
        if let Some(res) = self.custom.connection(model) {
            return res;
        }
        let (c, _) = self.find(model)?;
        let key = self.key(c).ok_or(Error::AccountsUnavailable)?;
        Ok(format!("api/{}/{:x}", c.id, Sha256::digest(key.as_bytes())))
    }
    fn find(&self, model: &str) -> Result<(&ApiConnection, &ApiModel), Error> {
        let mut parts = model.splitn(3, '/');
        if parts.next() != Some("api") {
            return Err(Error::AccountsUnavailable);
        }
        let id = parts.next().ok_or(Error::AccountsUnavailable)?;
        let model = parts.next().ok_or(Error::AccountsUnavailable)?;
        let c = self
            .connections
            .iter()
            .find(|c| c.id == id)
            .ok_or(Error::AccountsUnavailable)?;
        let m = c
            .models
            .iter()
            .find(|m| m.id == model)
            .ok_or(Error::AccountsUnavailable)?;
        Ok((c, m))
    }
    /// The route and key for one request, read from 1Password when what is
    /// saved is a reference.
    pub async fn credential(&self, model: &str) -> Result<(String, Credential), Error> {
        let (model, mut credential) = self.saved_credential(model)?;
        let key = onepassword::resolve_key(&credential.access_token)
            .await
            .map_err(|problem| Error::paused(problem.to_string()))?;
        if !key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(Error::paused(
                "This API key has spaces or line breaks. Check it in the provider's settings.",
            ));
        }
        credential.access_token = key.to_string();
        Ok((model, credential))
    }
    /// `access_token` is the key as saved, so it may still be a reference.
    fn saved_credential(&self, model: &str) -> Result<(String, Credential), Error> {
        if let Some(res) = self.custom.credential(model) {
            return res;
        }
        let (c, m) = self.find(model)?;
        let key = self.key(c).ok_or(Error::AccountsUnavailable)?;
        let encoded =
            m.id.bytes()
                .map(|b| {
                    if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.') {
                        (b as char).to_string()
                    } else {
                        format!("%{b:02X}")
                    }
                })
                .collect::<String>();
        Ok((
            m.id.clone(),
            Credential {
                connection_id: format!("api/{}/{:x}", c.id, Sha256::digest(key.as_bytes())),
                authorization_generation: 0,
                access_token: key.to_string(),
                route: Route {
                    endpoint: c.endpoint.replace("{model}", &encoded),
                    protocol: c.protocol,
                    subscription: c.subscription,
                    authentication: c.authentication,
                    betas: c.betas.clone(),
                    capabilities: Capabilities {
                        images: m.images.unwrap_or(c.capabilities.images),
                        ..c.capabilities.clone()
                    },
                    max_output_tokens: c.max_output_tokens,
                    allowed_reasoning: c.allowed_reasoning.clone(),
                    tool_namespace: c.tool_namespace.clone(),
                    include_encrypted_reasoning: c.include_encrypted_reasoning,
                    websocket: false,
                    client_version: None,
                },
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn connection() -> serde_json::Value {
        json!({"id":"fixture","protocol":"responses","endpoint":"https://example.invalid/v1/responses","apiKeyEnv":"PATH","capabilities":{"images":true,"tools":true,"reasoning":true,"promptCache":true},"models":[{"id":"org/model","label":"Fixture","contextWindowTokens":32000}]})
    }
    fn load(value: serde_json::Value) -> Result<ApiModels, Error> {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("providers.json");
        std::fs::write(&path, value.to_string()).unwrap();
        ApiModels::load(&path, ApiKeys::default(), CustomEndpoints::default())
    }
    #[test]
    fn configured_models_resolve_exact_routes_without_subscription_fallback() {
        // PATH is a nonsecret existing variable; no network request is made.
        let models = load(json!({"connections":[connection()]})).unwrap();
        assert_eq!(models.models()[0].id, "api/fixture/org/model");
        let (id, credential) = models.saved_credential("api/fixture/org/model").unwrap();
        assert_eq!(id, "org/model");
        assert!(!credential.route.subscription);
        assert_eq!(
            credential.connection_id,
            models.connection("api/fixture/org/model").unwrap()
        );
        assert!(models.saved_credential("api/unknown/org/model").is_err());
    }
    #[test]
    fn invalid_configuration_cannot_change_provider_or_authentication_routes() {
        assert!(load(json!({"connections":[connection(),connection()]})).is_err());
        let mut bad = connection();
        bad["endpoint"] = json!("http://example.invalid/");
        assert!(load(json!({"connections":[bad]})).is_err());
        let mut missing = connection();
        missing["apiKeyEnv"] = json!("ZUSE_TEST_NONEXISTENT_EVALUATION_CREDENTIAL");
        let models = load(json!({"connections":[missing]})).unwrap();
        assert!(
            !models
                .models()
                .iter()
                .any(|m| m.id.starts_with("api/fixture/"))
        );
        assert!(matches!(
            models.saved_credential("api/fixture/org/model"),
            Err(Error::AccountsUnavailable)
        ));
    }
}
