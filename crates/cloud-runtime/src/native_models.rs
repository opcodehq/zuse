//! Zuse's hosted model loop uses sealed provider grants, never CLI login files.
use crate::grants::{Credential, ProviderBroker};
use async_trait::async_trait;
use futures::StreamExt;
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use zuse_engine::harness_models::{HarnessModel, HostedModels};
use zuse_harness::{
    Error,
    transport::{Authentication, Capabilities, Credential as ModelCredential, Protocol, Route},
};
use zuse_protocol::{Model, cloud_catalog::native_provider};

fn failed() -> Error {
    Error::AccountsUnavailable
}
/// Shared by the launch catalog API and the hosted engine. No CLI is spawned.
pub async fn discover(
    provider: &str,
    credential: &Credential,
    catalog_version: &str,
) -> anyhow::Result<Vec<Model>> {
    let proxy = credential.proxy_base_url.as_deref();
    let api_key = credential.method == "api-key";
    let endpoint = match (provider, proxy, api_key) {
        (_, Some(base), _) => format!("{}/models", base.trim_end_matches('/')),
        ("codex", None, true) => "https://api.openai.com/v1/models".into(),
        ("codex", None, false) => "https://chatgpt.com/backend-api/codex/models".into(),
        ("grok", None, true) => "https://api.x.ai/v1/models".into(),
        ("grok", None, false) => "https://cli-chat-proxy.grok.com/v1/models".into(),
        _ => anyhow::bail!("native_model_provider_invalid"),
    };
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()?;
    let mut request = client.get(endpoint).bearer_auth(credential.secret.as_str());
    if proxy.is_none() && !api_key {
        if provider == "codex" {
            // Catalog protocol compatibility, independent of any installed CLI.
            request = request.query(&[("client_version", catalog_version)]);
            if let Some(account) = &credential.account_id {
                request = request.header("ChatGPT-Account-Id", account);
            }
        } else {
            request = request.header("X-XAI-Token-Auth", "xai-grok-cli");
            if let Some(account) = &credential.account_id {
                request = request.header("x-userid", account);
            }
        }
    }
    let response = request.send().await?;
    anyhow::ensure!(
        response.status().is_success(),
        "native_model_inventory_unavailable"
    );
    let mut stream = response.bytes_stream();
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        anyhow::ensure!(
            bytes.len() + chunk.len() <= 2 * 1024 * 1024,
            "native_model_inventory_too_large"
        );
        bytes.extend_from_slice(&chunk);
    }
    parse_inventory(provider, &serde_json::from_slice(&bytes)?)
}
pub fn parse_inventory(provider: &str, body: &serde_json::Value) -> anyhow::Result<Vec<Model>> {
    let rows = body["models"]
        .as_array()
        .or_else(|| body["data"].as_array())
        .ok_or_else(|| anyhow::anyhow!("native_model_inventory_invalid"))?;
    anyhow::ensure!(rows.len() <= 2048, "native_model_inventory_too_large");
    let mut models = BTreeMap::new();
    for row in rows {
        if row["hidden"] == true
            || row["metadata"]["hidden"] == true
            || row.get("visibility").is_some_and(|v| v != "list")
        {
            continue;
        }
        let Some(id) = row["slug"]
            .as_str()
            .or_else(|| row["id"].as_str())
            .filter(|id| zuse_protocol::cloud_catalog::valid_model_id(id))
        else {
            continue;
        };
        let lower = id.to_ascii_lowercase();
        if provider == "codex"
            && body["data"].is_array()
            && !(lower.starts_with("gpt-")
                || lower.starts_with("codex-")
                || (lower.starts_with('o')
                    && lower.as_bytes().get(1).is_some_and(u8::is_ascii_digit)))
        {
            continue;
        }

        if [
            "image", "video", "embed", "audio", "whisper", "tts", "imagine",
        ]
        .iter()
        .any(|term| lower.contains(term))
        {
            continue;
        }
        let id = format!("cloud/{provider}/{id}");
        models.insert(
            id.clone(),
            Model {
                label: row["display_name"]
                    .as_str()
                    .or_else(|| row["displayName"].as_str())
                    .unwrap_or(id.rsplit('/').next().unwrap())
                    .into(),
                id,
                description: None,
                reasoning_levels: vec![
                    zuse_protocol::ReasoningLevel::Low,
                    zuse_protocol::ReasoningLevel::Medium,
                    zuse_protocol::ReasoningLevel::High,
                ],
                options: vec![],
            },
        );
    }
    Ok(models.into_values().collect())
}

pub struct NativeModels {
    brokers: BTreeMap<String, Arc<ProviderBroker>>,
    baseline: Vec<Model>,
    bootstrap: tokio::sync::watch::Receiver<zuse_protocol::cloud::CloudRuntimeBootstrap>,
    cache: tokio::sync::Mutex<BTreeMap<String, (std::time::Instant, [u8; 32], Vec<Model>)>>,
}
impl NativeModels {
    pub fn new(
        brokers: impl IntoIterator<Item = (String, Arc<ProviderBroker>)>,
        baseline: Vec<Model>,
        bootstrap: tokio::sync::watch::Receiver<zuse_protocol::cloud::CloudRuntimeBootstrap>,
    ) -> Self {
        Self {
            brokers: brokers.into_iter().collect(),
            baseline,
            bootstrap,
            cache: Default::default(),
        }
    }
}
#[async_trait]
impl HostedModels for NativeModels {
    async fn models(&self, force: bool) -> Result<Vec<HarnessModel>, Error> {
        let mut models: BTreeMap<String, Model> = BTreeMap::new();
        let mut available = std::collections::BTreeSet::new();
        let catalog_version = self
            .bootstrap
            .borrow()
            .extra
            .get("nativeCatalogVersion")
            .and_then(serde_json::Value::as_str)
            .unwrap_or(zuse_protocol::cloud_catalog::CODEX_CATALOG_VERSION)
            .to_owned();
        for (provider, broker) in &self.brokers {
            if broker.resume_credential().await.is_err() {
                continue;
            }
            let Ok(credential) = broker.credential().await else {
                continue;
            };
            available.insert(provider.as_str());
            use sha2::Digest;
            let fingerprint: [u8; 32] = sha2::Sha256::digest(
                format!("{}\0{}", credential.secret.as_str(), catalog_version).as_bytes(),
            )
            .into();
            let mut cache = self.cache.lock().await;
            let cached = cache
                .get(provider)
                .filter(|(at, key, _)| {
                    !force && at.elapsed() < Duration::from_secs(60) && *key == fingerprint
                })
                .map(|(_, _, models)| models.clone());
            let live = match cached {
                Some(models) => Ok(models),
                None => discover(provider, &credential, &catalog_version).await,
            };
            if let Ok(live) = live {
                cache.insert(
                    provider.clone(),
                    (std::time::Instant::now(), fingerprint, live.clone()),
                );
                for model in live {
                    models.insert(model.id.clone(), model);
                }
            }
        }
        // Certified choices remain useful during provider inventory outages.
        for model in self.baseline.iter().filter(|model| {
            native_provider(&model.id).is_some_and(|provider| available.contains(provider))
        }) {
            models
                .entry(model.id.clone())
                .or_insert_with(|| model.clone());
        }
        Ok(models
            .into_values()
            .map(|m| HarnessModel {
                context_window_tokens: Some(zuse_harness::prompt::default_window(
                    m.id.splitn(3, '/').nth(2).unwrap_or(&m.id),
                )),
                auto_compact_token_limit: None,
                effective_context_window_percent: None,
                id: m.id,
                label: m.label,
                description: m.description,
                reasoning_levels: (!m.reasoning_levels.is_empty()).then_some(m.reasoning_levels),
            })
            .collect())
    }
    async fn credential(&self, model: &str) -> Result<(String, ModelCredential), Error> {
        let provider = native_provider(model).ok_or_else(failed)?;
        let broker = self.brokers.get(provider).ok_or_else(failed)?;
        let credential = broker.credential().await.map_err(|_| failed())?;
        let raw = model
            .strip_prefix(&format!("cloud/{provider}/"))
            .ok_or_else(failed)?;
        let api_key = credential.method == "api-key";
        let (endpoint, protocol, authentication, subscription) =
            if let Some(base) = &credential.proxy_base_url {
                (
                    format!(
                        "{}/{}",
                        base.trim_end_matches('/'),
                        if provider == "codex" {
                            "responses"
                        } else {
                            "chat/completions"
                        }
                    ),
                    if provider == "codex" {
                        Protocol::Responses
                    } else {
                        Protocol::ChatCompletions
                    },
                    Authentication::Bearer,
                    false,
                )
            } else {
                match (provider, api_key) {
                    ("codex", false) => (
                        "https://chatgpt.com/backend-api/codex/responses".into(),
                        Protocol::Responses,
                        Authentication::CodexOauth,
                        true,
                    ),
                    ("codex", true) => (
                        "https://api.openai.com/v1/responses".into(),
                        Protocol::Responses,
                        Authentication::Bearer,
                        false,
                    ),
                    ("grok", false) => (
                        "https://cli-chat-proxy.grok.com/v1/chat/completions".into(),
                        Protocol::ChatCompletions,
                        Authentication::GrokOauth,
                        true,
                    ),
                    _ => (
                        "https://api.x.ai/v1/chat/completions".into(),
                        Protocol::ChatCompletions,
                        Authentication::Bearer,
                        false,
                    ),
                }
            };
        use sha2::Digest;
        let connection_id = format!(
            "cloud/{provider}/{:x}",
            sha2::Sha256::digest(credential.secret.as_bytes())
        );
        Ok((
            raw.into(),
            ModelCredential {
                connection_id,
                access_token: credential.secret.to_string(),
                authorization_generation: 0,
                route: Route {
                    endpoint,
                    protocol,
                    authentication,
                    subscription,
                    betas: vec![],
                    capabilities: Capabilities {
                        images: true,
                        tools: true,
                        reasoning: true,
                        prompt_cache: provider != "grok",
                    },
                    max_output_tokens: 16384,
                    allowed_reasoning: None,
                    tool_namespace: None,
                    include_encrypted_reasoning: provider == "codex",
                },
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn live_inventory_accepts_new_ids_without_a_cli_catalog() {
        let models=parse_inventory("codex", &serde_json::json!({"models":[{"slug":"future-model","display_name":"Future","visibility":"list"},{"slug":"hidden","visibility":"hide"}]})).unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "cloud/codex/future-model");
        assert_eq!(
            zuse_protocol::cloud_catalog::native_provider(&models[0].id),
            Some("codex")
        );
        assert_eq!(
            parse_inventory(
                "grok",
                &serde_json::json!({"data":[{"id":"grok-future"},{"id":"grok-image"}]})
            )
            .unwrap()
            .len(),
            1
        );
    }
}
