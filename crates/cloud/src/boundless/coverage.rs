//! Which models the Boundless plans cover ("Unlimited" models).
//!
//! Boundless's `GET /v1/models` lists every model the inference API serves,
//! closed ones included (those are billed to our team at list price), and
//! carries no plan-coverage field. So coverage is decided here:
//!
//! 1. an explicit allow-list of open models (`BOUNDLESS_UNLIMITED_MODELS`),
//! 2. minus closed model families, even when misconfigured into the list,
//! 3. narrowed to the live `/v1/models` list once one has been read.
//!
//! An unknown model is never covered, so it runs on credits. When the live
//! list cannot be read, the last good list (or the allow-list alone) stands:
//! allow-listed models are known, and only those ever reach Boundless.
use super::{BoundlessError, validate_origin_url};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    sync::RwLock,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

pub const UNLIMITED_MODELS_ENV: &str = "BOUNDLESS_UNLIMITED_MODELS";
/// Open models the Boundless plans cover, when the env names none.
pub const DEFAULT_UNLIMITED_MODELS: &str = "qwen/qwen4-35b-a3b,z-ai/glm-5.3-flash";
/// How long a live model list is trusted before it is read again.
const LIVE_TTL: Duration = Duration::from_secs(10 * 60);
/// Failed reads are retried no more often than this.
const RETRY_AFTER: Duration = Duration::from_secs(60);

/// Closed models Boundless bills to the team at list price. They never run
/// on a plan, whatever the allow-list says.
pub fn closed_model(id: &str) -> bool {
    let id = id.trim().to_ascii_lowercase();
    let (maker, name) = id.split_once('/').unwrap_or(("", id.as_str()));
    matches!(
        maker,
        "anthropic" | "openai" | "google" | "x-ai" | "xai" | "cohere"
    ) || ["claude", "gpt", "gemini", "grok", "o1", "o3", "o4"]
        .iter()
        .any(|family| name.starts_with(family))
}

pub fn parse_allow_list(raw: &str) -> BTreeSet<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|id| !id.is_empty() && id.len() <= 256 && !closed_model(id))
        .map(str::to_owned)
        .collect()
}

#[derive(Default)]
struct Live {
    ids: Option<BTreeSet<String>>,
    read_at: Option<Instant>,
    tried_at: Option<Instant>,
}

pub struct Coverage {
    allowed: BTreeSet<String>,
    models_url: String,
    http: reqwest::Client,
    live: RwLock<Live>,
}

impl Coverage {
    pub fn new(allowed: BTreeSet<String>, inference_url: &str) -> anyhow::Result<Self> {
        Ok(Self {
            allowed,
            models_url: models_url(inference_url)?,
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(5))
                .timeout(Duration::from_secs(10))
                .build()?,
            live: RwLock::new(Live::default()),
        })
    }

    pub fn allowed(&self) -> &BTreeSet<String> {
        &self.allowed
    }

    /// Whether the plans cover `model` as far as is known now. No I/O.
    pub fn covers(&self, model: &str) -> bool {
        self.upstream(model).is_some()
    }

    /// The Boundless id that serves our catalog's `model`, when the plans
    /// cover it as far as is known now. Our catalog names models without a
    /// maker (`qwen4-35b-a3b`) while Boundless names them with one
    /// (`qwen/qwen4-35b-a3b`): an allow-listed id matches our id exactly or
    /// by its name after the maker. No I/O.
    pub fn upstream(&self, model: &str) -> Option<String> {
        if closed_model(model) {
            return None;
        }
        let id = self.allowed.iter().find(|id| {
            id.as_str() == model || id.rsplit_once('/').is_some_and(|(_, name)| name == model)
        })?;
        let live = self.live.read().unwrap_or_else(|e| e.into_inner());
        live.ids
            .as_ref()
            .is_none_or(|ids| ids.contains(id))
            .then(|| id.clone())
    }

    /// Re-read the live list with `key` when it is stale. Failures keep the
    /// last good list and are retried later; they never fail a request.
    pub async fn refresh(&self, key: &str) {
        {
            let live = self.live.read().unwrap_or_else(|e| e.into_inner());
            let fresh = live.read_at.is_some_and(|at| at.elapsed() < LIVE_TTL);
            let retrying = live.tried_at.is_some_and(|at| at.elapsed() < RETRY_AFTER);
            if fresh || retrying {
                return;
            }
        }
        self.live
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .tried_at = Some(Instant::now());
        match self.read(key).await {
            Ok(ids) => {
                let mut live = self.live.write().unwrap_or_else(|e| e.into_inner());
                live.ids = Some(ids);
                live.read_at = Some(Instant::now());
            }
            Err(error) => {
                tracing::warn!(code = error.code(), "Boundless model list unavailable");
            }
        }
    }

    async fn read(&self, key: &str) -> Result<BTreeSet<String>, BoundlessError> {
        let key = Zeroizing::new(key.to_owned());
        let response = self
            .http
            .get(&self.models_url)
            .bearer_auth(key.as_str())
            .send()
            .await
            .map_err(|_| BoundlessError::Unavailable("network_error".into()))?;
        if !response.status().is_success() {
            return Err(BoundlessError::Unavailable(format!(
                "http_{}",
                response.status().as_u16()
            )));
        }
        let value: Value = response
            .json()
            .await
            .map_err(|_| BoundlessError::Unavailable("invalid_json".into()))?;
        parse_model_list(&value).ok_or_else(|| BoundlessError::Unavailable("invalid_json".into()))
    }

    #[cfg(test)]
    pub(crate) fn set_live(&self, ids: Option<BTreeSet<String>>) {
        let mut live = self.live.write().unwrap();
        live.read_at = ids.as_ref().map(|_| Instant::now());
        live.ids = ids;
    }
}

/// `{"data":[{"id":..}]}` (or a bare array) into its ids.
pub(crate) fn parse_model_list(value: &Value) -> Option<BTreeSet<String>> {
    let list = value
        .get("data")
        .or_else(|| value.get("models"))
        .unwrap_or(value)
        .as_array()?;
    Some(
        list.iter()
            .filter_map(|entry| entry.get("id").and_then(Value::as_str).or(entry.as_str()))
            .map(str::to_owned)
            .collect(),
    )
}

/// The models endpoint next to the configured responses endpoint:
/// `https://host/v1/responses` -> `https://host/v1/models`.
pub(crate) fn models_url(inference_url: &str) -> anyhow::Result<String> {
    let base = validate_origin_url(inference_url, super::INFERENCE_URL_ENV)?;
    Ok(match base.strip_suffix("/responses") {
        Some(prefix) => format!("{prefix}/models"),
        None => format!("{base}/models"),
    })
}
