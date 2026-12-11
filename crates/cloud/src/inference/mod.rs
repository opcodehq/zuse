//! Zuse-managed inference. The upstream key never reaches a client or a log.
mod catalog;
mod ledger;
mod lifecycle;
mod stream;
#[cfg(test)]
mod tests;
use crate::{access::AccessKind, error::ApiError, routes::AppState, store::Store};
use axum::{
    Json,
    body::Body,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
pub use catalog::Model;
use futures::StreamExt;
use ledger::{Admission, Ledger, VerifiedUsage};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Semaphore, mpsc};
use zeroize::Zeroizing;
pub const MIGRATION: &str = include_str!("../../migrations/0087_managed_inference.sql");
pub const BODY_LIMIT: usize = 2 * 1024 * 1024;

struct AdmittedRequest {
    owner: String,
    id: String,
    model: Model,
}

pub struct Inference {
    key: Zeroizing<String>,
    models: Vec<Model>,
    accounts: std::collections::BTreeSet<String>,
    endpoint: String,
    http: reqwest::Client,
    slots: Arc<Semaphore>,
}
impl Inference {
    /// No config files or credentials are written. Missing key disables the feature.
    pub fn from_env() -> anyhow::Result<Option<Self>> {
        let Some(key) = std::env::var("EXPLABS_API_KEY")
            .ok()
            .filter(|k| !k.is_empty())
        else {
            return Ok(None);
        };
        let raw = std::env::var("ZUSE_INFERENCE_MODELS").map_err(|_| {
            anyhow::anyhow!("ZUSE_INFERENCE_MODELS is required when inference is enabled")
        })?;
        let models: Vec<Model> = serde_json::from_str(&raw)
            .map_err(|_| anyhow::anyhow!("Invalid ZUSE_INFERENCE_MODELS"))?;
        let accounts = std::env::var("ZUSE_INFERENCE_ACCOUNTS")
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        Self::new(key, models, accounts).map(Some)
    }
    fn new(
        key: String,
        models: Vec<Model>,
        accounts: std::collections::BTreeSet<String>,
    ) -> anyhow::Result<Self> {
        anyhow::ensure!(
            !key.is_empty() && !models.is_empty() && models.len() <= 128,
            "Invalid inference settings"
        );
        let mut ids = std::collections::HashSet::new();
        for model in &models {
            model.validate()?;
            anyhow::ensure!(ids.insert(&model.id), "Duplicate inference model");
        }
        Ok(Self {
            key: Zeroizing::new(key),
            models,
            accounts,
            endpoint: "https://api.experientiallabs.ai/v1/responses".into(),
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(10))
                .read_timeout(lifecycle::READ_IDLE)
                .build()?,
            slots: Arc::new(Semaphore::new(32)),
        })
    }
    fn authorize(&self, owner: &str) -> Result<(), ApiError> {
        if self.accounts.contains(owner) {
            Ok(())
        } else {
            Err(ApiError::forbidden("managed_inference_not_enabled"))
        }
    }
    async fn execute(
        self: Arc<Self>,
        ledger: Arc<dyn Ledger>,
        owner: String,
        id: String,
        chat: String,
        body: Value,
    ) -> Result<Response, ApiError> {
        self.authorize(&owner)?;
        let permit = self.slots.clone().try_acquire_owned().map_err(|_| {
            ApiError::new(StatusCode::TOO_MANY_REQUESTS, "inference_capacity_exceeded")
        })?;
        let (body, model, estimate) = catalog::prepare(body, &self.models)?;
        let bytes = serde_json::to_vec(&body)
            .map_err(|_| ApiError::bad_request("invalid_inference_request"))?;
        ledger
            .admit(Admission {
                owner: &owner,
                id: &id,
                chat: &chat,
                model: &model,
                estimate,
            })
            .await?;
        let (sender, receiver) = mpsc::channel::<Result<axum::body::Bytes, std::io::Error>>(8);
        let response_id = id.clone();
        let request = AdmittedRequest { owner, id, model };
        // Own dispatch after durable admission even if the caller disconnects. A bounded
        // deadline completes accounting without depending on the response consumer.
        let forwarding_failed = Arc::new(AtomicBool::new(false));
        let failed = forwarding_failed.clone();
        tokio::spawn(async move {
            let result = tokio::time::timeout(
                lifecycle::STREAM_DEADLINE,
                self.run(ledger.clone(), &request, bytes, &sender, &failed),
            )
            .await
            .unwrap_or_else(|_| Err(ApiError::unavailable("inference_stream_deadline")));
            if let Err(error) = &result {
                tracing::warn!(
                    code = error.code,
                    "Managed inference requires reconciliation"
                );
                let event = format!(
                    "event: error\ndata: {{\"type\":\"error\",\"error\":{{\"code\":\"{}\"}}}}\n\n",
                    error.code
                );
                if sender.try_send(Ok(event.into())).is_err() && !sender.is_closed() {
                    failed.store(true, Ordering::Release);
                }
            }
            // A terminal event closes the client stream before any billing wait.
            drop(sender);
            drop(permit);
            let cleanup = async {
                match result {
                    Ok(Some(usage)) => {
                        if ledger
                            .complete(&request.owner, &request.id, usage)
                            .await
                            .is_ok()
                        {
                            return;
                        }
                    }
                    _ => {}
                }
                let _ = ledger.reconcile(&request.owner, &request.id).await;
            };
            let _ = tokio::time::timeout(Duration::from_secs(10), cleanup).await;
        });
        let stream = futures::stream::unfold((receiver, false), move |(mut receiver, reported)| {
            let failed = forwarding_failed.clone();
            async move {
                match receiver.recv().await {
                    Some(value) => Some((value, (receiver, reported))),
                    None if !reported && failed.load(Ordering::Acquire) => Some((
                        Err(std::io::Error::other("inference_forwarding_interrupted")),
                        (receiver, true),
                    )),
                    None => None,
                }
            }
        });
        Ok((
            [
                ("content-type", "text/event-stream"),
                ("cache-control", "no-store"),
                ("x-accel-buffering", "no"),
                ("x-zuse-request-id", response_id.as_str()),
            ],
            Body::from_stream(stream),
        )
            .into_response())
    }
    async fn run(
        &self,
        ledger: Arc<dyn Ledger>,
        request: &AdmittedRequest,
        body: Vec<u8>,
        sender: &mpsc::Sender<Result<axum::body::Bytes, std::io::Error>>,
        forwarding_failed: &AtomicBool,
    ) -> Result<Option<VerifiedUsage>, ApiError> {
        let AdmittedRequest { owner, id, model } = request;
        let response = self
            .http
            .post(&self.endpoint)
            .bearer_auth(self.key.as_str())
            .header("content-type", "application/json")
            .header("accept", "text/event-stream")
            .header("x-client-request-id", id.as_str())
            .body(body)
            .send()
            .await
            .map_err(|_| ApiError::unavailable("inference_upstream_unreachable"))?;
        if let Some(upstream) = response
            .headers()
            .get("x-request-id")
            .and_then(|v| v.to_str().ok())
            .filter(|s| s.len() <= 256)
        {
            ledger.upstream_id(owner, id, upstream).await?;
        }
        if !response.status().is_success() {
            // Only explicit request/auth rejection proves no generation was admitted.
            if matches!(
                response.status().as_u16(),
                400 | 401 | 403 | 404 | 422 | 429
            ) {
                ledger.release(owner, id).await?;
                let _ = sender.try_send(Ok("event: error\ndata: {\"type\":\"error\",\"error\":{\"code\":\"inference_upstream_rejected\"}}\n\n".into()));
                return Ok(None);
            }
            return Err(ApiError::unavailable("inference_upstream_failed"));
        }
        if !response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|s| s.starts_with("text/event-stream"))
        {
            return Err(ApiError::unavailable("invalid_inference_content_type"));
        }
        ledger.streaming(owner, id).await?;
        let mut stream = response.bytes_stream();
        let mut accounting = stream::Accounting::default();
        let mut forwarding = true;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| ApiError::unavailable("inference_stream_interrupted"))?;
            let end = accounting.push(&chunk)?;
            let chunk = chunk.slice(..end);
            // Continue reading usage after disconnect or backpressure. Never leave the
            // upstream stream waiting on an absent UI consumer.
            if forwarding {
                match tokio::time::timeout(Duration::from_secs(1), sender.send(Ok(chunk))).await {
                    Ok(Ok(())) => {}
                    Ok(Err(_)) => forwarding = false,
                    Err(_) => {
                        forwarding = false;
                        forwarding_failed.store(true, Ordering::Release);
                    }
                }
            }
            if accounting.terminal {
                break;
            }
        }
        if !accounting.terminal {
            return Err(ApiError::unavailable("inference_stream_interrupted"));
        }
        // Return verified usage to settlement after the client stream closes.
        Ok(accounting.usage.and_then(|(input_tokens, output_tokens)| {
            model
                .cost(input_tokens, output_tokens)
                .ok()
                .map(|charge_micros| VerifiedUsage {
                    input_tokens,
                    output_tokens,
                    charge_micros,
                })
        }))
    }
}

async fn workspace_allowed_models(store: &Store, owner: &str) -> Result<Vec<String>, ApiError> {
    let Some(org) = owner.strip_prefix("organization:") else {
        return Ok(vec![]);
    };
    let policy = crate::routes::workspace_model_controls::policy(&store.pool, org).await?;
    Ok(serde_json::from_value(policy["allowedModels"].clone()).unwrap_or_default())
}
fn managed_model_allowed(allowed: &[String], model: &str) -> bool {
    allowed.is_empty() || allowed.iter().any(|id| id == model)
}
pub async fn models(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let Some(inference) = &state.store.inference else {
        return Ok(Json(json!({"data":[]})));
    };
    if inference.authorize(&access.owner_id).is_err() {
        return Ok(Json(json!({"data":[]})));
    }
    let allowed = workspace_allowed_models(&state.store, &access.owner_id).await?;
    let models: Vec<_> = inference
        .models
        .iter()
        .filter(|model| managed_model_allowed(&allowed, &model.id))
        .collect();
    Ok(Json(json!({"data": models, "object":"list"})))
}
pub async fn responses(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Response, ApiError> {
    let access = state.access(&headers, AccessKind::Content).await?;
    let inference = state
        .store
        .inference
        .clone()
        .ok_or_else(|| ApiError::unavailable("managed_inference_disabled"))?;
    let allowed = workspace_allowed_models(&state.store, &access.owner_id).await?;
    if let Some(model) = body["model"].as_str() {
        if !managed_model_allowed(&allowed, model) {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "workspace_model_not_allowed",
            ));
        }
    }
    let id =
        header(&headers, "x-zuse-request-id")?.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let chat = header(&headers, "x-zuse-chat-id")?.unwrap_or_else(|| id.clone());
    inference
        .execute(
            Arc::new(ledger::Database(state.store)),
            access.owner_id,
            id,
            chat,
            body,
        )
        .await
}
/// The team workspace's catalog. Requests are billed to the workspace.
pub async fn workspace_models(
    State(state): State<AppState>,
    Path(organization): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    models(
        State(state),
        crate::routes::workspace_scoped(headers, &organization)?,
    )
    .await
}
/// Inference billed to the team workspace's pooled credits.
pub async fn workspace_responses(
    State(state): State<AppState>,
    Path(organization): Path<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Response, ApiError> {
    responses(
        State(state),
        crate::routes::workspace_scoped(headers, &organization)?,
        Json(body),
    )
    .await
}
fn header(headers: &HeaderMap, name: &str) -> Result<Option<String>, ApiError> {
    if headers.get_all(name).iter().count() > 1 {
        return Err(ApiError::bad_request("invalid_inference_header"));
    }
    headers
        .get(name)
        .map(|v| {
            v.to_str()
                .ok()
                .filter(|s| {
                    !s.is_empty()
                        && s.len() <= 256
                        && s.bytes().all(|b| {
                            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':' | b'.')
                        })
                })
                .map(str::to_owned)
                .ok_or_else(|| ApiError::bad_request("invalid_inference_header"))
        })
        .transpose()
}
impl Store {
    pub(super) fn inference_pool(&self) -> &sqlx::PgPool {
        self.inference_writer.as_ref().unwrap_or(&self.pool)
    }
    pub fn with_inference(mut self, inference: Inference, writer: sqlx::PgPool) -> Self {
        self.inference_writer = Some(writer);
        self.inference = Some(Arc::new(inference));
        self
    }
}
