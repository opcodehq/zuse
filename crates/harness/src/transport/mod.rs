//! Native provider protocols. No scheduling, tool execution or credential renewal.
mod diagnostics;
mod watchdog;
use crate::{Error, ModelInput, ModelOutput, RequestBudget, Usage};
use async_trait::async_trait;
pub use diagnostics::{CacheDiagnostic, CacheRead, PrefixChange, Timing};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;
pub use watchdog::Limits;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Protocol {
    Responses,
    Messages,
    GenerateContent,
    ChatCompletions,
}
/// Select credentials explicitly; protocol defaults preserve API-key behavior.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Authentication {
    #[default]
    ProtocolDefault,
    Bearer,
    /// Zuse account authentication; include durable request and chat attribution.
    ManagedInference,
    /// Messages subscription OAuth includes provider-required caller attribution.
    AnthropicOauth,
    /// Existing local Codex ChatGPT login, using the Codex subscription endpoint.
    CodexOauth,
    /// Local Grok CLI login, using the CLI chat proxy.
    GrokOauth,
}
impl Authentication {
    fn is_protocol_default(&self) -> bool {
        *self == Self::ProtocolDefault
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    pub images: bool,
    pub tools: bool,
    pub reasoning: bool,
    pub prompt_cache: bool,
}
/// Credentials are owned by the account service; never log this type.
pub struct Credential {
    pub connection_id: String,
    pub access_token: String,
    pub authorization_generation: u64,
    pub route: Route,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Route {
    pub endpoint: String,
    pub protocol: Protocol,
    pub subscription: bool,
    #[serde(default, skip_serializing_if = "Authentication::is_protocol_default")]
    pub authentication: Authentication,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub betas: Vec<String>,
    pub capabilities: Capabilities,
    pub max_output_tokens: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_reasoning: Option<Vec<String>>,
    #[serde(default)]
    pub tool_namespace: Option<String>,
    #[serde(default)]
    pub include_encrypted_reasoning: bool,
    /// Use persistent WebSocket mode for OpenAI Responses API when supported,
    /// falling back to HTTP SSE if the upgrade handshake fails.
    #[serde(default)]
    pub websocket: bool,
    /// The installed Grok CLI version, sent as `x-grok-client-version` on the
    /// Grok login route. That endpoint refuses a request without it (HTTP 426,
    /// "Your Grok CLI version (none) is outdated"). Filled in just before the
    /// request; [`GROK_CLIENT_VERSION_FALLBACK`] when it can't be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_version: Option<String>,
}
/// Sent when the installed Grok CLI's version can't be read. The Grok login
/// endpoint accepts 1.0.13 or later; this is the CLI release computers ship.
pub const GROK_CLIENT_VERSION_FALLBACK: &str = "1.0.70";
impl Route {
    /// The `x-grok-client-version` value: the installed CLI's version when it
    /// is a plain version string, otherwise the pinned fallback.
    pub fn grok_client_version(&self) -> &str {
        self.client_version
            .as_deref()
            .filter(|v| {
                !v.is_empty()
                    && v.len() <= 64
                    && v.bytes().next().is_some_and(|b| b.is_ascii_digit())
                    && v.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+'))
            })
            .unwrap_or(GROK_CLIENT_VERSION_FALLBACK)
    }
    fn client_attribution(&self) -> Option<&'static str> {
        (self.authentication == Authentication::AnthropicOauth).then_some(concat!(
            "x-anthropic-billing-header: cc_version=",
            env!("CARGO_PKG_VERSION"),
            "; cc_entrypoint=cli;"
        ))
    }
    fn beta_header(&self) -> String {
        if self.authentication != Authentication::AnthropicOauth {
            return self.betas.join(",");
        }
        let mut flags = vec!["claude-code-20250219", "oauth-2025-04-20"];
        for flag in &self.betas {
            if !flags.contains(&flag.as_str()) {
                flags.push(flag);
            }
        }
        flags.join(",")
    }
    pub fn validate_authentication(&self) -> Result<(), Error> {
        if self.max_output_tokens == 0
            || self.allowed_reasoning.as_ref().is_some_and(|v| {
                v.is_empty()
                    || v.len() > 16
                    || v.iter().any(|s| {
                        s.is_empty()
                            || s.len() > 32
                            || !s
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                    })
            })
        {
            return Err(failed("invalid_provider_capabilities"));
        }
        if self.authentication == Authentication::GrokOauth
            && (self.protocol != Protocol::ChatCompletions || !self.subscription)
        {
            return Err(failed("unsupported_oauth_route"));
        }
        if self.authentication == Authentication::CodexOauth
            && (self.protocol != Protocol::Responses || !self.subscription)
        {
            return Err(failed("unsupported_oauth_route"));
        }
        if self.authentication == Authentication::AnthropicOauth
            && (self.protocol != Protocol::Messages || !self.subscription)
        {
            return Err(failed("unsupported_oauth_route"));
        }
        if self.betas.len() > 16
            || (!self.betas.is_empty() && self.protocol != Protocol::Messages)
            || self.betas.iter().any(|beta| {
                beta.is_empty()
                    || beta.len() > 128
                    || !beta.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
        {
            return Err(failed("invalid_provider_betas"));
        }
        Ok(())
    }
    pub fn subscription(provider: &str) -> Result<Self, Error> {
        let endpoint = match provider {
            // Registered direct token-sharing flow. First-party CLI OAuth uses
            // a different endpoint; never swap those authentication routes.
            "chatgpt" => "https://api.openai.com/v1/responses",
            "supergrok" => "https://api.x.ai/v1/responses",
            _ => return Err(failed("unsupported_subscription_route")),
        };
        Ok(Self {
            endpoint: endpoint.into(),
            protocol: Protocol::Responses,
            subscription: true,
            authentication: Authentication::ProtocolDefault,
            betas: Vec::new(),
            capabilities: Capabilities {
                images: true,
                tools: true,
                reasoning: true,
                prompt_cache: provider == "chatgpt",
            },
            max_output_tokens: 16384,
            allowed_reasoning: None,
            tool_namespace: if provider == "chatgpt" {
                Some("zuse".into())
            } else {
                None
            },
            include_encrypted_reasoning: provider == "chatgpt",
            websocket: false,
            client_version: None,
        })
    }
}
#[async_trait]
pub trait ModelTransport: Send + Sync {
    async fn request(
        &self,
        input: ModelInput,
        credential: Credential,
    ) -> Result<ModelOutput, Error>;
    async fn close(&self);
}
#[derive(Clone)]
pub struct NativeTransport {
    client: reqwest::Client,
    stop: CancellationToken,
    admission: Arc<tokio::sync::Semaphore>,
    budget: Option<Arc<dyn RequestBudget>>,
    observer: Arc<dyn Fn(Attempt) + Send + Sync>,
    diagnostics: Arc<diagnostics::Monitor>,
    ws: Arc<ws::WsPool>,
    limits: Limits,
}
pub(super) fn failed(code: &str) -> Error {
    Error::Model {
        code: code.into(),
        status: None,
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attempt {
    pub request_id: String,
    pub root_id: String,
    pub agent_id: String,
    pub model: String,
    pub connection_id: String,
    pub purpose: crate::RequestPurpose,
    pub retry_index: u32,
    pub billing_route: String,
    pub dispatched: bool,
    pub elapsed_ms: f64,
    pub usage: Option<Usage>,
    pub error_code: Option<String>,
    pub prefix_fingerprint: String,
    #[serde(default)]
    pub timing: Timing,
    #[serde(default)]
    pub cache: CacheDiagnostic,
    /// Until when the provider keeps what this request sent, in Unix
    /// milliseconds. `None` when it kept nothing, or never says how long.
    #[serde(default)]
    pub cached_until: Option<i64>,
}
impl NativeTransport {
    pub fn with_budget(mut self, budget: Arc<dyn RequestBudget>) -> Self {
        self.budget = Some(budget);
        self
    }
    /// Replaces the default wait bounds ([`Limits::default`]).
    pub fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }
    pub fn with_observer(mut self, observer: Arc<dyn Fn(Attempt) + Send + Sync>) -> Self {
        self.observer = observer;
        self
    }
    pub fn new() -> Result<Self, Error> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(std::time::Duration::from_secs(15))
            .pool_max_idle_per_host(4)
            .build()
            .map_err(|_| failed("transport_initialization"))?;
        Ok(Self {
            client,
            stop: CancellationToken::new(),
            admission: Arc::new(tokio::sync::Semaphore::new(32)),
            budget: None,
            observer: Arc::new(|_| {}),
            diagnostics: Arc::new(diagnostics::Monitor::default()),
            ws: Arc::new(ws::WsPool::default()),
            limits: Limits::default(),
        })
    }
}
mod request;
mod stream;
mod ws;
use futures::StreamExt;
use serde_json::Value;

#[async_trait]
impl ModelTransport for NativeTransport {
    async fn request(
        &self,
        input: ModelInput,
        credential: Credential,
    ) -> Result<ModelOutput, Error> {
        let mut audit = AttemptGuard::new(
            &input,
            &credential,
            self.observer.clone(),
            self.diagnostics.clone(),
        );
        let result = tokio::select! {biased;_=self.stop.cancelled()=>Err(Error::Interrupted),_=input.cancel.cancelled()=>Err(Error::Interrupted),result=self.send(&input,&credential,&audit)=>result};
        audit.attempt.usage = result.as_ref().ok().map(|output| output.usage.clone());
        audit.attempt.error_code = result.as_ref().err().map(|error| match error {
            Error::Model { code, .. } => code.clone(),
            Error::Interrupted => "interrupted".into(),
            _ => "request_failed".into(),
        });
        result
    }
    async fn close(&self) {
        self.stop.cancel();
        self.admission.close();
        self.ws.close().await;
    }
}
impl NativeTransport {
    async fn send(
        &self,
        input: &ModelInput,
        credential: &Credential,
        audit: &AttemptGuard,
    ) -> Result<ModelOutput, Error> {
        let admission_started = std::time::Instant::now();
        let _permit = self
            .limits
            .reserve("model_admission_timeout", async {
                self.admission
                    .acquire()
                    .await
                    .map_err(|_| Error::Interrupted)
            })
            .await?;
        audit
            .timing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .admission_ms = Some(admission_started.elapsed().as_secs_f64() * 1000.);
        let preparation_started = std::time::Instant::now();
        let url = reqwest::Url::parse(&credential.route.endpoint)
            .map_err(|_| failed("invalid_model_endpoint"))?;
        if url.scheme() != "https"
            && !(url.scheme() == "http"
                && matches!(url.host_str(), Some("127.0.0.1" | "::1" | "localhost")))
        {
            return Err(failed("insecure_model_endpoint"));
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(failed("invalid_model_endpoint"));
        }
        credential.route.validate_authentication()?;
        let body_value = request::body(input, credential)?;
        if credential.route.websocket && credential.route.protocol == Protocol::Responses {
            audit
                .timing
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .preparation_ms = Some(preparation_started.elapsed().as_secs_f64() * 1000.);
            match self
                .ws
                .send(
                    input,
                    credential,
                    body_value.clone(),
                    self.budget.as_ref(),
                    audit,
                    self.limits,
                )
                .await?
            {
                ws::WsResult::Completed(output) => return Ok(*output),
                ws::WsResult::FallbackToHttp => {}
            }
        }
        let body = serde_json::to_vec(&body_value).map_err(|_| failed("invalid_model_request"))?;
        if body.len() > 96 * 1024 * 1024 {
            return Err(failed("model_input_too_large"));
        }
        let mut request = self
            .client
            .post(url)
            .header("content-type", "application/json")
            .header("accept", "text/event-stream")
            .body(body);
        let mut key = reqwest::header::HeaderValue::from_str(&credential.access_token)
            .map_err(|_| failed("invalid_model_credential"))?;
        key.set_sensitive(true);
        if credential.route.protocol == Protocol::Messages {
            request = request.header("anthropic-version", "2023-06-01");
            let betas = credential.route.beta_header();
            if !betas.is_empty() {
                request = request.header("anthropic-beta", betas);
            }
        }
        request = match (credential.route.authentication, credential.route.protocol) {
            (Authentication::ProtocolDefault, Protocol::Messages) => {
                request.header("x-api-key", key)
            }
            (Authentication::ProtocolDefault, Protocol::GenerateContent) => {
                request.header("x-goog-api-key", key)
            }
            _ => request.bearer_auth(&credential.access_token),
        };
        if credential.route.authentication == Authentication::ManagedInference {
            request = request
                .header("x-zuse-request-id", &audit.attempt.request_id)
                .header("x-zuse-chat-id", &input.root_id);
        }
        if credential.route.authentication == Authentication::GrokOauth {
            request = request
                .header("X-XAI-Token-Auth", "xai-grok-cli")
                .header("x-grok-model-override", &input.model)
                .header(
                    "x-grok-client-version",
                    credential.route.grok_client_version(),
                );
        }
        if credential.route.authentication == Authentication::CodexOauth {
            use base64::Engine as _;
            let claims = credential
                .access_token
                .split('.')
                .nth(1)
                .and_then(|s| {
                    base64::engine::general_purpose::URL_SAFE_NO_PAD
                        .decode(s)
                        .ok()
                })
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
            if let Some(account) = claims
                .as_ref()
                .and_then(|c| c["https://api.openai.com/auth"]["chatgpt_account_id"].as_str())
            {
                request = request.header("chatgpt-account-id", account);
            }
            request = request.header("originator", "zuse");
        }
        audit
            .timing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .preparation_ms = Some(preparation_started.elapsed().as_secs_f64() * 1000.);
        if let Some(budget) = &self.budget {
            self.limits
                .reserve("model_budget_timeout", budget.reserve())
                .await?;
        }
        audit
            .dispatched
            .store(true, std::sync::atomic::Ordering::Release);
        let dispatch_started = std::time::Instant::now();
        let response = tokio::time::timeout(self.limits.headers, request.send())
            .await
            .map_err(|_| failed("model_headers_timeout"))?
            .map_err(|_| failed("model_connection_failed"))?;
        audit
            .timing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .headers_ms = Some(dispatch_started.elapsed().as_secs_f64() * 1000.);
        let stream_started = std::time::Instant::now();
        let status = response.status();
        if !status.is_success() {
            // A limit that lasts longer than a busy model is waited for (a
            // plan's hours) is not a busy model.
            let later = response
                .headers()
                .get("retry-after")
                .and_then(|value| value.to_str().ok()?.trim().parse::<u64>().ok())
                .is_some_and(|seconds| seconds > crate::broker::BUSY_LIMIT.as_secs());
            let mut stream = response.bytes_stream();
            let mut body = Vec::new();
            while let Some(chunk) =
                tokio::time::timeout(std::time::Duration::from_secs(30), stream.next())
                    .await
                    .map_err(|_| failed("model_timeout"))?
            {
                let chunk = chunk.map_err(|_| failed("model_connection_failed"))?;
                if body.len() + chunk.len() > 64 * 1024 {
                    break;
                }
                body.extend_from_slice(&chunk);
            }
            let value: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let mut code = refusal_code(&value, status.as_u16());
            if later && crate::broker::busy(&code) {
                code = format!("http_{}", status.as_u16());
            }
            return Err(Error::Model {
                code,
                status: Some(status.as_u16()),
            });
        }
        let mut chunks = response.bytes_stream();
        let mut decoder = stream::Sse::default();
        let mut assembly = stream::Assembly::new(audit.started);
        let mut trailer_deadline = None;
        let mut watchdog = watchdog::Watchdog::start(self.limits, reasoning_requested(input));
        loop {
            let deadline = trailer_deadline.unwrap_or_else(|| watchdog.deadline());
            let chunk = match tokio::time::timeout_at(deadline, chunks.next()).await {
                Ok(Some(Ok(chunk))) => chunk,
                // Once STOP is validated, a missing trailer or broken connection
                // cannot invalidate the completed output.
                _ if assembly.done => break,
                Ok(None) => break,
                Ok(Some(Err(_))) => return Err(failed("stream_interrupted")),
                Err(_) => return Err(watchdog.expired()),
            };
            for data in decoder.push(&chunk)? {
                if data == b"[DONE]" {
                    if credential.route.protocol != Protocol::ChatCompletions {
                        return Err(failed("unexpected_stream_terminator"));
                    }
                    // A transport terminator alone cannot establish model completion.
                    assembly.end_chat()?;
                } else {
                    let value =
                        serde_json::from_slice(&data).map_err(|_| failed("invalid_stream_json"))?;
                    let result = assembly.event(input, credential.route.protocol, value);
                    *audit.partial.lock().unwrap_or_else(|e| e.into_inner()) =
                        assembly.partial_usage(credential.route.protocol);
                    {
                        let mut timing = audit.timing.lock().unwrap_or_else(|e| e.into_inner());
                        timing.first_content_ms = assembly.first_content_ms;
                        timing.first_text_ms = assembly.first_token_ms;
                        timing.stream_ms = Some(stream_started.elapsed().as_secs_f64() * 1000.);
                    }
                    result?;
                }
                watchdog.observe(assembly.progress);
                // A validated terminal event completes the model request. The
                // connection may remain open or fail after delivering it.
                if assembly.done {
                    if credential.route.protocol != Protocol::GenerateContent
                        || assembly.usage.is_object()
                    {
                        return assembly.finish(
                            input,
                            credential,
                            audit.attempt.request_id.clone(),
                        );
                    }
                    // This protocol may send usage in a separate event after
                    // STOP. Bound the whole trailer wait, including keepalives.
                    trailer_deadline.get_or_insert_with(|| {
                        tokio::time::Instant::now() + std::time::Duration::from_millis(500)
                    });
                }
            }
        }
        if !assembly.done && !decoder.complete() {
            return Err(failed("stream_incomplete"));
        }
        assembly.finish(input, credential, audit.attempt.request_id.clone())
    }
}
#[cfg(test)]
mod stall_tests;
#[cfg(test)]
mod tests;

/// Reasoning was asked for, so the model may think before its first event.
fn reasoning_requested(input: &ModelInput) -> bool {
    input
        .reasoning
        .as_deref()
        .is_some_and(|level| !matches!(level, "none" | "minimal"))
}

/// Provider qualification is routing metadata, never part of the wire model ID.
pub fn model_name(model: &str) -> &str {
    if model.starts_with("api/") || model.starts_with("local/") {
        model.splitn(3, '/').nth(2).unwrap_or(model)
    } else {
        model
            .strip_prefix("managed/")
            .or_else(|| model.strip_prefix("chatgpt/"))
            .or_else(|| model.strip_prefix("supergrok/"))
            .unwrap_or(model)
    }
}

/// Reports even when an outer cancellation drops the transport future. The
/// observer is diagnostic and cannot turn unwinding into a process abort.
struct AttemptGuard {
    attempt: Attempt,
    timing: std::sync::Mutex<Timing>,
    probe: Option<diagnostics::Probe>,
    diagnostics: Arc<diagnostics::Monitor>,
    started: std::time::Instant,
    /// How long the provider keeps what it reads.
    keeps: Option<std::time::Duration>,
    dispatched: std::sync::atomic::AtomicBool,
    partial: std::sync::Mutex<Option<Usage>>,
    observer: Arc<dyn Fn(Attempt) + Send + Sync>,
    report: Arc<dyn Fn(Attempt) + Send + Sync>,
}
impl AttemptGuard {
    fn new(
        input: &ModelInput,
        credential: &Credential,
        observer: Arc<dyn Fn(Attempt) + Send + Sync>,
        diagnostics: Arc<diagnostics::Monitor>,
    ) -> Self {
        let started = std::time::Instant::now();
        let fingerprint = request::fingerprint(input, credential);
        let probe = diagnostics.begin(
            &input.root_id,
            &input.agent_id,
            &credential.connection_id,
            &input.model,
            &fingerprint,
            &input.messages,
        );
        Self {
            timing: std::sync::Mutex::new(Timing::default()),
            probe: Some(probe),
            diagnostics,
            started,
            dispatched: std::sync::atomic::AtomicBool::new(false),
            partial: std::sync::Mutex::new(None),
            observer,
            report: input.report.clone(),
            attempt: Attempt {
                request_id: uuid::Uuid::new_v4().to_string(),
                root_id: input.root_id.clone(),
                agent_id: input.agent_id.clone(),
                model: input.model.clone(),
                connection_id: credential.connection_id.clone(),
                purpose: input.purpose,
                retry_index: input.retry_index,
                billing_route: if credential.route.subscription {
                    "subscription"
                } else {
                    "api"
                }
                .into(),
                dispatched: false,
                elapsed_ms: 0.,
                usage: None,
                error_code: Some("request_abandoned".into()),
                prefix_fingerprint: fingerprint,
                timing: Timing::default(),
                cache: CacheDiagnostic::default(),
                cached_until: None,
            },
            keeps: diagnostics::keeps(&credential.route, &input.model),
        }
    }
}
impl Drop for AttemptGuard {
    fn drop(&mut self) {
        self.attempt.dispatched = self.dispatched.load(std::sync::atomic::Ordering::Acquire);
        self.attempt.elapsed_ms = self.started.elapsed().as_secs_f64() * 1000.;
        if self.attempt.usage.is_none() {
            self.attempt.usage = self
                .partial
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
        }
        if let Some(usage) = &mut self.attempt.usage {
            usage.connection_id = self.attempt.connection_id.clone();
            usage.request_id = Some(self.attempt.request_id.clone());
            usage.purpose = self.attempt.purpose;
            usage.billing_route = Some(self.attempt.billing_route.clone());
            usage.prefix_fingerprint = Some(self.attempt.prefix_fingerprint.clone());
        }
        self.attempt.timing = self
            .timing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(probe) = self.probe.take() {
            self.diagnostics.finish(probe, &mut self.attempt);
        }
        self.attempt.cached_until = diagnostics::cached_until(
            &self.attempt,
            self.keeps,
            std::time::SystemTime::now() - self.started.elapsed(),
        );
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            (self.observer)(self.attempt.clone())
        }));
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            (self.report)(self.attempt.clone())
        }));
    }
}
/// The code of a refused model request. Zuse's gateway answers
/// `{"error":"<code>"}`; only codes listed here are kept, never provider text.
fn refusal_code(body: &Value, status: u16) -> String {
    let error = &body["error"];
    [&error["code"], error, &error["type"]]
        .into_iter()
        .filter_map(Value::as_str)
        .find(|code| {
            crate::broker::busy(code)
                || matches!(
                    *code,
                    "cloud_usage_cap_reached"
                        | "cloud_member_limit_reached"
                        | "inference_computer_spend_limit"
                        | "inference_owner_spend_limit"
                        | "subscription_sharing_usage_limit_exceeded"
                        | "subscription_sharing_unavailable"
                )
        })
        .map_or_else(|| format!("http_{status}"), str::to_owned)
}
#[cfg(test)]
mod refusal_tests {
    use super::*;
    #[test]
    fn refusals_keep_only_known_codes() {
        for (body, code) in [
            (
                serde_json::json!({"error":"cloud_usage_cap_reached"}),
                "cloud_usage_cap_reached",
            ),
            (
                serde_json::json!({"error":{"code":"subscription_sharing_unavailable"}}),
                "subscription_sharing_unavailable",
            ),
            (
                serde_json::json!({"error":"private prompt text"}),
                "http_403",
            ),
            (serde_json::Value::Null, "http_403"),
            (
                serde_json::json!({"error":{"type":"rate_limit_error","code":null}}),
                "rate_limit_error",
            ),
            (
                serde_json::json!({"error":{"type":"usage_limit_reached"}}),
                "http_403",
            ),
            (
                serde_json::json!({"error":"inference_computer_spend_limit"}),
                "inference_computer_spend_limit",
            ),
        ] {
            assert_eq!(refusal_code(&body, 403), code);
        }
    }
}
