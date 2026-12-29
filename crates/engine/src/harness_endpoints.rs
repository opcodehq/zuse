//! User-configured custom inference endpoints (Vercel Token Pass, OpenRouter,
//! company gateways, local Ollama/vLLM). Config metadata lives in
//! `custom-endpoints.json`; API keys, or the 1Password references that stand
//! for them, live in an owner-only `custom-endpoint-keys.json` beside it and
//! never leave the engine.
use crate::harness_models::HarnessModel;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
    time::Duration,
};
use zeroize::Zeroizing;
use zuse_harness::{
    Error,
    transport::{Authentication, Capabilities, Credential, Protocol, Route},
};
use zuse_protocol::{
    InferenceEndpoint, InferenceEndpointModel, InferenceProtocol, ProbeInferenceEndpointResult,
    SaveInferenceEndpointRequest,
    secret_reference::{self, SecretProblem, is_reference, saved_form, shown},
};
use zuse_providers::onepassword;

const MAX_ENDPOINTS: usize = 64;
const MAX_MODELS_PER_ENDPOINT: usize = 512;
const DEFAULT_MAX_OUTPUT_TOKENS: u32 = 16384;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EndpointError {
    InvalidLabel,
    InvalidEndpoint(String),
    InvalidKey,
    TooManyEndpoints,
    UnknownEndpoint,
    ProbeFailed(String),
    Reference(SecretProblem),
    Storage,
}

impl std::fmt::Display for EndpointError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidLabel => f.write_str("Enter a name for this endpoint (1–80 characters)."),
            Self::InvalidEndpoint(msg) => f.write_str(msg),
            Self::InvalidKey => {
                f.write_str("Paste the whole API key, without spaces or line breaks.")
            }
            Self::TooManyEndpoints => {
                f.write_str("Too many inference endpoints configured (limit 64).")
            }
            Self::UnknownEndpoint => f.write_str("Unknown inference endpoint."),
            Self::ProbeFailed(msg) => f.write_str(msg),
            Self::Reference(problem) => write!(f, "{problem}"),
            Self::Storage => f.write_str("The inference endpoint could not be saved."),
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredEndpoint {
    id: String,
    label: String,
    /// Normalized base URL without trailing slash (e.g. `https://ai-gateway.vercel.sh/v1`).
    endpoint: String,
    protocol: InferenceProtocol,
    #[serde(default)]
    cloud_sync: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preset: Option<String>,
    #[serde(default)]
    models: Vec<InferenceEndpointModel>,
}

#[derive(Default)]
struct Store {
    endpoints: Vec<StoredEndpoint>,
    keys: BTreeMap<String, Zeroizing<String>>,
}

/// Live-reloading store of user-configured inference endpoints. Cloning shares
/// the same underlying state so `HarnessModels` sees edits immediately.
#[derive(Clone, Default)]
pub(crate) struct CustomEndpoints {
    config_path: Option<PathBuf>,
    keys_path: Option<PathBuf>,
    state: Arc<RwLock<Store>>,
}

impl CustomEndpoints {
    pub fn open(dir: &Path) -> Self {
        let config_path = dir.join("custom-endpoints.json");
        let keys_path = dir.join("custom-endpoint-keys.json");
        let endpoints: Vec<StoredEndpoint> = std::fs::read(&config_path)
            .ok()
            .filter(|b| b.len() <= 1024 * 1024)
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let keys: BTreeMap<String, Zeroizing<String>> = std::fs::read(&keys_path)
            .ok()
            .filter(|b| b.len() <= 256 * 1024)
            .and_then(|b| serde_json::from_slice::<BTreeMap<String, String>>(&b).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|(_, k)| valid_key(k))
            .map(|(id, k)| (id, Zeroizing::new(k)))
            .collect();
        Self {
            config_path: Some(config_path),
            keys_path: Some(keys_path),
            state: Arc::new(RwLock::new(Store { endpoints, keys })),
        }
    }

    pub fn list(&self) -> Vec<InferenceEndpoint> {
        let guard = self.state.read().unwrap_or_else(|e| e.into_inner());
        guard
            .endpoints
            .iter()
            .map(|e| (e, guard.keys.get(&e.id)))
            .map(|(e, key)| InferenceEndpoint {
                id: e.id.clone(),
                label: e.label.clone(),
                endpoint: e.endpoint.clone(),
                protocol: e.protocol,
                has_key: key.is_some(),
                secret_reference: key.and_then(|key| shown(key)),
                cloud_sync: e.cloud_sync && !is_loopback_http(&e.endpoint),
                preset: e.preset.clone(),
                models: e.models.clone(),
            })
            .collect()
    }

    pub fn saved_key(&self, id: &str) -> Option<Zeroizing<String>> {
        self.state
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .keys
            .get(id)
            .cloned()
    }

    pub fn save(
        &self,
        req: SaveInferenceEndpointRequest,
    ) -> Result<Vec<InferenceEndpoint>, EndpointError> {
        let label = req.label.trim().to_owned();
        if label.is_empty() || label.chars().count() > 80 || label.chars().any(char::is_control) {
            return Err(EndpointError::InvalidLabel);
        }
        let normalized = normalize_base_url(&req.endpoint)?;
        let api_key = match &req.api_key {
            Some(key) => Some(saved_form(key.trim()).map_err(EndpointError::Reference)?),
            None => None,
        };
        if api_key
            .as_ref()
            .is_some_and(|k| !k.is_empty() && !valid_key(k))
        {
            return Err(EndpointError::InvalidKey);
        }

        let mut models = Vec::new();
        for m in req.models.into_iter().take(MAX_MODELS_PER_ENDPOINT) {
            let mid = m.id.trim().to_owned();
            if mid.is_empty() || mid.len() > 256 || mid.chars().any(char::is_whitespace) {
                continue;
            }
            if models.iter().any(|x: &InferenceEndpointModel| x.id == mid) {
                continue;
            }
            let mlabel = if m.label.trim().is_empty() {
                humanize_model_id(&mid)
            } else {
                m.label.trim().chars().take(128).collect()
            };
            models.push(InferenceEndpointModel {
                id: mid,
                label: mlabel,
                context_window_tokens: m.context_window_tokens.clamp(4_096, 10_000_000),
            });
        }

        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        let mut next_endpoints = guard.endpoints.clone();
        let mut next_keys = guard.keys.clone();

        let id = match req.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(existing) => {
                if !valid_id(existing) {
                    return Err(EndpointError::UnknownEndpoint);
                }
                existing.to_owned()
            }
            None => unique_slug(&label, &next_endpoints),
        };
        match api_key {
            Some(key) if key.is_empty() => {
                next_keys.remove(&id);
            }
            Some(key) => {
                next_keys.insert(id.clone(), Zeroizing::new(key));
            }
            None => {}
        }
        // A cloud computer can't read this computer's 1Password.
        let cloud_sync = req.cloud_sync
            && !is_loopback_http(&normalized)
            && !next_keys.get(&id).is_some_and(|key| is_reference(key));

        let stored = StoredEndpoint {
            id: id.clone(),
            label,
            endpoint: normalized,
            protocol: req.protocol,
            cloud_sync,
            preset: req
                .preset
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty() && s.len() <= 64),
            models,
        };

        if let Some(slot) = next_endpoints.iter_mut().find(|e| e.id == id) {
            *slot = stored;
        } else {
            if next_endpoints.len() >= MAX_ENDPOINTS {
                return Err(EndpointError::TooManyEndpoints);
            }
            next_endpoints.push(stored);
        }

        if let Some(path) = &self.config_path {
            persist_json(path, &next_endpoints)?;
        }
        if let Some(path) = &self.keys_path {
            persist_keys(path, &next_keys)?;
        }

        guard.endpoints = next_endpoints;
        guard.keys = next_keys;
        drop(guard);
        Ok(self.list())
    }

    pub fn delete(&self, id: &str) -> Result<Vec<InferenceEndpoint>, EndpointError> {
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        let before = guard.endpoints.len();
        let mut next_endpoints = guard.endpoints.clone();
        next_endpoints.retain(|e| e.id != id);
        if next_endpoints.len() == before {
            return Err(EndpointError::UnknownEndpoint);
        }
        let mut next_keys = guard.keys.clone();
        next_keys.remove(id);

        if let Some(path) = &self.config_path {
            persist_json(path, &next_endpoints)?;
        }
        if let Some(path) = &self.keys_path {
            persist_keys(path, &next_keys)?;
        }
        guard.endpoints = next_endpoints;
        guard.keys = next_keys;
        drop(guard);
        Ok(self.list())
    }

    pub fn models(&self) -> Vec<HarnessModel> {
        let guard = self.state.read().unwrap_or_else(|e| e.into_inner());
        guard
            .endpoints
            .iter()
            .filter(|e| guard.keys.contains_key(&e.id) || is_loopback_http(&e.endpoint))
            .flat_map(|e| {
                e.models.iter().map(|m| HarnessModel {
                    description: Some(e.label.clone()),
                    reasoning_levels: None,
                    id: format!("api/{}/{}", e.id, m.id),
                    label: m.label.clone(),
                    context_window_tokens: Some(m.context_window_tokens),
                    auto_compact_token_limit: None,
                    effective_context_window_percent: None,
                    unlimited: false,
                })
            })
            .collect()
    }

    pub fn connection(&self, model: &str) -> Option<Result<String, Error>> {
        let (id, _) = parse_api_model(model)?;
        let guard = self.state.read().unwrap_or_else(|e| e.into_inner());
        let ep = guard.endpoints.iter().find(|e| e.id == id)?;
        let key = guard
            .keys
            .get(&ep.id)
            .map(|k| k.as_str())
            .or_else(|| is_loopback_http(&ep.endpoint).then_some("local"));
        Some(match key {
            Some(k) => Ok(format!("api/{}/{:x}", ep.id, Sha256::digest(k.as_bytes()))),
            None => Err(Error::AccountsUnavailable),
        })
    }

    pub fn credential(&self, model: &str) -> Option<Result<(String, Credential), Error>> {
        let (id, model_id) = parse_api_model(model)?;
        let guard = self.state.read().unwrap_or_else(|e| e.into_inner());
        let ep = guard.endpoints.iter().find(|e| e.id == id)?;
        let m = ep.models.iter().find(|m| m.id == model_id)?;
        let key = match guard.keys.get(&ep.id) {
            Some(k) => k.to_string(),
            None if is_loopback_http(&ep.endpoint) => "local".to_owned(),
            None => return Some(Err(Error::AccountsUnavailable)),
        };
        let protocol = to_transport_protocol(ep.protocol);
        let auth = match ep.protocol {
            InferenceProtocol::Messages => Authentication::ProtocolDefault,
            InferenceProtocol::ChatCompletions | InferenceProtocol::Responses => {
                Authentication::Bearer
            }
        };
        Some(Ok((
            m.id.clone(),
            Credential {
                connection_id: format!("api/{}/{:x}", ep.id, Sha256::digest(key.as_bytes())),
                authorization_generation: 0,
                access_token: key,
                route: Route {
                    endpoint: inference_url(&ep.endpoint, ep.protocol),
                    protocol,
                    subscription: ep.preset.as_deref() == Some("vercel-token-pass"),
                    authentication: auth,
                    betas: Vec::new(),
                    capabilities: Capabilities {
                        images: true,
                        tools: true,
                        reasoning: true,
                        prompt_cache: true,
                    },
                    max_output_tokens: DEFAULT_MAX_OUTPUT_TOKENS,
                    allowed_reasoning: None,
                    tool_namespace: None,
                    include_encrypted_reasoning: false,
                    websocket: false,
                    client_version: None,
                },
            },
        )))
    }

    /// Calls `GET <base>/models` against the endpoint to verify connectivity
    /// and discover available models.
    pub async fn probe(
        &self,
        endpoint: &str,
        protocol: InferenceProtocol,
        api_key: Option<&str>,
        existing_id: Option<&str>,
    ) -> Result<ProbeInferenceEndpointResult, EndpointError> {
        let normalized = normalize_base_url(endpoint)?;
        let effective_key = api_key
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .map(|k| Zeroizing::new(k.to_owned()))
            .or_else(|| existing_id.and_then(|id| self.saved_key(id)));
        let effective_key = match effective_key {
            Some(key) => Some(
                onepassword::resolve_key(&key)
                    .await
                    .map_err(EndpointError::Reference)?,
            ),
            None => None,
        };

        let models_url = format!("{normalized}/models");
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(8))
            .timeout(Duration::from_secs(12))
            .build()
            .map_err(|_| EndpointError::ProbeFailed("Could not create HTTP client.".into()))?;

        let mut req = client.get(&models_url).header("accept", "application/json");
        if protocol == InferenceProtocol::Messages {
            req = req.header("anthropic-version", "2023-06-01");
            if let Some(k) = &effective_key {
                req = req.header("x-api-key", k.as_str());
            }
        } else if let Some(k) = &effective_key {
            req = req.bearer_auth(k.as_str());
        }

        let resp = req.send().await.map_err(|e| {
            if e.is_timeout() {
                EndpointError::ProbeFailed("Connection timed out reaching the endpoint.".into())
            } else {
                EndpointError::ProbeFailed(
                    "Could not reach the endpoint. Check the URL and network.".into(),
                )
            }
        })?;

        let status = resp.status();
        if status.as_u16() == 401 || status.as_u16() == 403 {
            return Err(EndpointError::ProbeFailed(
                "Authentication failed (401/403). Check your API key.".into(),
            ));
        }
        if !status.is_success() {
            return Err(EndpointError::ProbeFailed(format!(
                "Endpoint returned HTTP {}.",
                status.as_u16()
            )));
        }

        let body: serde_json::Value = resp.json().await.map_err(|_| {
            EndpointError::ProbeFailed("Endpoint did not return valid JSON from /models.".into())
        })?;
        let models = parse_models_response(&body);
        Ok(ProbeInferenceEndpointResult {
            endpoint: normalized,
            models,
        })
    }
}

pub(crate) fn normalize_base_url(raw: &str) -> Result<String, EndpointError> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() || trimmed.len() > 1024 {
        return Err(EndpointError::InvalidEndpoint(
            "Enter a valid HTTPS (or local http://localhost) endpoint URL.".into(),
        ));
    }
    let mut url = reqwest::Url::parse(trimmed).map_err(|_| {
        EndpointError::InvalidEndpoint(
            "Enter a valid URL (for example https://ai-gateway.vercel.sh/v1).".into(),
        )
    })?;
    let loopback = matches!(url.host_str(), Some("127.0.0.1" | "::1" | "localhost"));
    if url.scheme() != "https" && !(url.scheme() == "http" && loopback) {
        return Err(EndpointError::InvalidEndpoint(
            "Use https:// (plain http:// is only allowed for localhost / 127.0.0.1).".into(),
        ));
    }
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(EndpointError::InvalidEndpoint(
            "Endpoint URL cannot include credentials, query parameters, or fragments.".into(),
        ));
    }
    let stripped = {
        let path = url.path().trim_end_matches('/');
        path.strip_suffix("/chat/completions")
            .or_else(|| path.strip_suffix("/responses"))
            .or_else(|| path.strip_suffix("/messages"))
            .or_else(|| path.strip_suffix("/models"))
            .unwrap_or(path)
            .to_owned()
    };
    url.set_path(&stripped);
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

pub(crate) fn inference_url(base: &str, protocol: InferenceProtocol) -> String {
    let base = base.trim_end_matches('/');
    let suffix = match protocol {
        InferenceProtocol::ChatCompletions => "/chat/completions",
        InferenceProtocol::Responses => "/responses",
        InferenceProtocol::Messages => "/messages",
    };
    format!("{base}{suffix}")
}

pub(crate) fn is_loopback_http(endpoint: &str) -> bool {
    reqwest::Url::parse(endpoint).is_ok_and(|u| {
        u.scheme() == "http" && matches!(u.host_str(), Some("127.0.0.1" | "::1" | "localhost"))
    })
}

fn to_transport_protocol(p: InferenceProtocol) -> Protocol {
    match p {
        InferenceProtocol::ChatCompletions => Protocol::ChatCompletions,
        InferenceProtocol::Responses => Protocol::Responses,
        InferenceProtocol::Messages => Protocol::Messages,
    }
}

fn parse_api_model(model: &str) -> Option<(&str, &str)> {
    let mut parts = model.splitn(3, '/');
    if parts.next() != Some("api") {
        return None;
    }
    Some((parts.next()?, parts.next()?))
}

fn parse_models_response(body: &serde_json::Value) -> Vec<InferenceEndpointModel> {
    let rows = body["data"]
        .as_array()
        .or_else(|| body["models"].as_array())
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let mut out = Vec::new();
    for row in rows {
        let Some(id) = row["id"]
            .as_str()
            .or_else(|| row["slug"].as_str())
            .filter(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_whitespace))
        else {
            continue;
        };
        let lower = id.to_ascii_lowercase();
        if [
            "embed",
            "whisper",
            "tts-",
            "dall-e",
            "image-gen",
            "moderation",
        ]
        .iter()
        .any(|skip| lower.contains(skip))
        {
            continue;
        }
        if out.iter().any(|m: &InferenceEndpointModel| m.id == id) {
            continue;
        }
        let label = row["display_name"]
            .as_str()
            .or_else(|| row["name"].as_str())
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.trim().chars().take(128).collect())
            .unwrap_or_else(|| humanize_model_id(id));
        let context_window_tokens = row["context_window"]
            .as_u64()
            .or_else(|| row["context_length"].as_u64())
            .or_else(|| row["max_input_tokens"].as_u64())
            .filter(|n| *n >= 4_096 && *n <= 10_000_000)
            .unwrap_or(128_000);
        out.push(InferenceEndpointModel {
            id: id.to_owned(),
            label,
            context_window_tokens,
        });
        if out.len() >= MAX_MODELS_PER_ENDPOINT {
            break;
        }
    }
    out
}

fn humanize_model_id(id: &str) -> String {
    let tail = id.rsplit('/').next().unwrap_or(id);
    tail.split(['-', '_'])
        .filter(|s| !s.is_empty())
        .map(|part| {
            let lower = part.to_ascii_lowercase();
            if matches!(lower.as_str(), "gpt" | "glm" | "ai" | "api" | "llm" | "oss") {
                lower.to_ascii_uppercase()
            } else {
                let mut chars = part.chars();
                match chars.next() {
                    Some(c) => format!("{}{}", c.to_uppercase(), chars.as_str()),
                    None => String::new(),
                }
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// A key, or the 1Password reference that stands for one.
fn valid_key(key: &str) -> bool {
    match secret_reference::parse(key) {
        Some(reference) => reference.is_ok(),
        None => !key.is_empty() && key.len() <= 2048 && key.bytes().all(|b| b.is_ascii_graphic()),
    }
}

fn unique_slug(label: &str, existing: &[StoredEndpoint]) -> String {
    let mut base: String = label
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    while base.contains("--") {
        base = base.replace("--", "-");
    }
    let base = base.trim_matches('-');
    let base = if base.is_empty() { "endpoint" } else { base };
    let base: String = base.chars().take(48).collect();
    if !existing.iter().any(|e| e.id == base) {
        return base;
    }
    for n in 2..=999 {
        let candidate = format!("{base}-{n}");
        if !existing.iter().any(|e| e.id == candidate) {
            return candidate;
        }
    }
    format!("{base}-{}", uuid::Uuid::new_v4().simple())
}

fn persist_json<T: Serialize>(path: &Path, value: &T) -> Result<(), EndpointError> {
    use std::io::Write;
    let dir = path.parent().ok_or(EndpointError::Storage)?;
    std::fs::create_dir_all(dir).map_err(|_| EndpointError::Storage)?;
    let bytes = serde_json::to_vec_pretty(value).map_err(|_| EndpointError::Storage)?;
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(|_| EndpointError::Storage)?;
    file.write_all(&bytes).map_err(|_| EndpointError::Storage)?;
    file.as_file()
        .sync_all()
        .map_err(|_| EndpointError::Storage)?;
    file.persist(path).map_err(|_| EndpointError::Storage)?;
    Ok(())
}

fn persist_keys(
    path: &Path,
    keys: &BTreeMap<String, Zeroizing<String>>,
) -> Result<(), EndpointError> {
    use std::io::Write;
    let dir = path.parent().ok_or(EndpointError::Storage)?;
    std::fs::create_dir_all(dir).map_err(|_| EndpointError::Storage)?;
    let plain: BTreeMap<&str, &str> = keys.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let bytes = Zeroizing::new(serde_json::to_vec(&plain).map_err(|_| EndpointError::Storage)?);
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(|_| EndpointError::Storage)?;
    file.write_all(&bytes).map_err(|_| EndpointError::Storage)?;
    file.as_file()
        .sync_all()
        .map_err(|_| EndpointError::Storage)?;
    file.persist(path).map_err(|_| EndpointError::Storage)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_base_and_full_endpoints() {
        assert_eq!(
            normalize_base_url("https://ai-gateway.vercel.sh/v1/chat/completions").unwrap(),
            "https://ai-gateway.vercel.sh/v1"
        );
        assert_eq!(
            normalize_base_url("https://ai-gateway.vercel.sh/v1/").unwrap(),
            "https://ai-gateway.vercel.sh/v1"
        );
        assert_eq!(
            inference_url(
                "https://ai-gateway.vercel.sh/v1",
                InferenceProtocol::ChatCompletions
            ),
            "https://ai-gateway.vercel.sh/v1/chat/completions"
        );
        assert!(normalize_base_url("http://example.com/v1").is_err());
        assert!(normalize_base_url("http://127.0.0.1:11434/v1").is_ok());
    }

    #[test]
    fn save_resolve_and_delete_custom_endpoint() {
        let dir = tempfile::tempdir().unwrap();
        let store = CustomEndpoints::open(dir.path());
        let saved = store
            .save(SaveInferenceEndpointRequest {
                id: None,
                label: "Vercel Token Pass".into(),
                endpoint: "https://ai-gateway.vercel.sh/v1".into(),
                protocol: InferenceProtocol::ChatCompletions,
                api_key: Some("vck_test_123".into()),
                cloud_sync: true,
                preset: Some("vercel-token-pass".into()),
                models: vec![InferenceEndpointModel {
                    id: "deepseek/deepseek-v3.2".into(),
                    label: "DeepSeek V3.2".into(),
                    context_window_tokens: 128_000,
                }],
            })
            .unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].id, "vercel-token-pass");
        assert!(saved[0].has_key);
        assert!(saved[0].cloud_sync);

        let models = store.models();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "api/vercel-token-pass/deepseek/deepseek-v3.2");

        let (raw_id, cred) = store
            .credential("api/vercel-token-pass/deepseek/deepseek-v3.2")
            .unwrap()
            .unwrap();
        assert_eq!(raw_id, "deepseek/deepseek-v3.2");
        assert_eq!(
            cred.route.endpoint,
            "https://ai-gateway.vercel.sh/v1/chat/completions"
        );

        let after_delete = store.delete("vercel-token-pass").unwrap();
        assert!(after_delete.is_empty());
        assert!(store.models().is_empty());
    }

    #[test]
    fn a_reference_is_kept_here_and_not_synced() {
        let dir = tempfile::tempdir().unwrap();
        let store = CustomEndpoints::open(dir.path());
        let save = |id: Option<&str>, api_key: Option<&str>| {
            store.save(SaveInferenceEndpointRequest {
                id: id.map(str::to_owned),
                label: "Gateway".into(),
                endpoint: "https://gateway.example/v1".into(),
                protocol: InferenceProtocol::ChatCompletions,
                api_key: api_key.map(str::to_owned),
                cloud_sync: true,
                preset: None,
                models: vec![],
            })
        };
        let reference = "op://My Vault/Gateway/key";
        let saved = save(None, Some(reference)).unwrap();
        assert_eq!(saved[0].secret_reference.as_deref(), Some(reference));
        assert!(!saved[0].cloud_sync);
        // Editing something else keeps the reference, and keeps it here.
        assert!(!save(Some("gateway"), None).unwrap()[0].cloud_sync);
        let reopened = CustomEndpoints::open(dir.path()).list();
        assert_eq!(reopened[0].secret_reference.as_deref(), Some(reference));
        assert!(matches!(
            save(Some("gateway"), Some("op://nowhere")),
            Err(EndpointError::Reference(SecretProblem::Malformed))
        ));

        let replaced = save(Some("gateway"), Some("made-up-key")).unwrap();
        assert_eq!(replaced[0].secret_reference, None);
        assert!(replaced[0].cloud_sync);
    }

    #[test]
    fn loopback_http_disables_cloud_sync() {
        let dir = tempfile::tempdir().unwrap();
        let store = CustomEndpoints::open(dir.path());
        let saved = store
            .save(SaveInferenceEndpointRequest {
                id: None,
                label: "Local Ollama".into(),
                endpoint: "http://127.0.0.1:11434/v1".into(),
                protocol: InferenceProtocol::ChatCompletions,
                api_key: None,
                cloud_sync: true,
                preset: Some("local".into()),
                models: vec![InferenceEndpointModel {
                    id: "qwen3-coder:30b".into(),
                    label: "Qwen3 Coder".into(),
                    context_window_tokens: 128_000,
                }],
            })
            .unwrap();
        assert!(!saved[0].cloud_sync);
        assert_eq!(store.models().len(), 1);
    }
}
