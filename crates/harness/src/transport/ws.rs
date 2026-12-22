//! Persistent WebSocket session pool for OpenAI Responses API.
//! Reuses an open connection per `(connection, auth_gen, model, root, agent, endpoint)`
//! and sends incremental `previous_response_id` + tail items when history is append-only.
use super::*;
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream,
    tungstenite::{
        Message as WsMessage,
        client::IntoClientRequest,
        http::{HeaderName, HeaderValue},
    },
};

const MAX_IDLE_SESSIONS: usize = 8;
const IDLE_TTL: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
struct SessionKey {
    connection_id: String,
    authorization_generation: u64,
    model: String,
    root_id: String,
    agent_id: String,
    endpoint: String,
}

impl SessionKey {
    fn new(input: &ModelInput, credential: &Credential) -> Self {
        Self {
            connection_id: credential.connection_id.clone(),
            authorization_generation: credential.authorization_generation,
            model: input.model.clone(),
            root_id: input.root_id.clone(),
            agent_id: input.agent_id.clone(),
            endpoint: credential.route.endpoint.clone(),
        }
    }
}

struct WsSession {
    socket: WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>,
    last_used: Instant,
    last_fingerprint: String,
    last_response_id: Option<String>,
    last_input_hashes: Vec<[u8; 32]>,
    last_output_count: usize,
}

#[derive(Default)]
pub(super) struct WsPool {
    sessions: Mutex<HashMap<SessionKey, WsSession>>,
}

pub(super) enum WsResult {
    Completed(Box<ModelOutput>),
    /// Handshake/upgrade failed before dispatching any model request; caller
    /// may transparently fall back to HTTP POST SSE.
    FallbackToHttp,
}

fn item_hash(item: &Value) -> [u8; 32] {
    let bytes = serde_json::to_vec(item).unwrap_or_default();
    Sha256::digest(&bytes).into()
}

fn is_assistant_output_item(item: &Value) -> bool {
    match item["type"].as_str() {
        Some("reasoning" | "function_call") => true,
        Some("message") => item["role"].as_str() == Some("assistant"),
        _ => false,
    }
}

fn ws_url(endpoint: &str) -> Result<String, Error> {
    if let Some(rest) = endpoint.strip_prefix("https://") {
        Ok(format!("wss://{rest}"))
    } else if let Some(rest) = endpoint.strip_prefix("http://") {
        Ok(format!("ws://{rest}"))
    } else if endpoint.starts_with("wss://") || endpoint.starts_with("ws://") {
        Ok(endpoint.to_owned())
    } else {
        Err(failed("invalid_model_endpoint"))
    }
}

fn build_ws_request(
    url: &str,
    input: &ModelInput,
    credential: &Credential,
    request_id: &str,
) -> Result<tokio_tungstenite::tungstenite::http::Request<()>, Error> {
    let mut req = url
        .into_client_request()
        .map_err(|_| failed("invalid_model_endpoint"))?;
    let headers = req.headers_mut();
    let auth = HeaderValue::from_str(&format!("Bearer {}", credential.access_token))
        .map_err(|_| failed("invalid_model_credential"))?;
    headers.insert(HeaderName::from_static("authorization"), auth);

    if credential.route.authentication == Authentication::ManagedInference {
        if let Ok(v) = HeaderValue::from_str(request_id) {
            headers.insert(HeaderName::from_static("x-zuse-request-id"), v);
        }
        if let Ok(v) = HeaderValue::from_str(&input.root_id) {
            headers.insert(HeaderName::from_static("x-zuse-chat-id"), v);
        }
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
            && let Ok(v) = HeaderValue::from_str(account)
        {
            headers.insert(HeaderName::from_static("chatgpt-account-id"), v);
        }
        headers.insert(
            HeaderName::from_static("originator"),
            HeaderValue::from_static("zuse"),
        );
    }
    Ok(req)
}

impl WsPool {
    pub async fn close(&self) {
        let mut guard = self.sessions.lock().await;
        let drained: Vec<WsSession> = guard.drain().map(|(_, s)| s).collect();
        drop(guard);
        for mut session in drained {
            let _ = session.socket.close(None).await;
        }
    }

    async fn take(&self, key: &SessionKey) -> Option<WsSession> {
        let mut guard = self.sessions.lock().await;
        let now = Instant::now();
        guard.retain(|_, s| now.duration_since(s.last_used) < IDLE_TTL);
        guard.remove(key)
    }

    async fn put(&self, key: SessionKey, mut session: WsSession) {
        session.last_used = Instant::now();
        let mut guard = self.sessions.lock().await;
        let now = Instant::now();
        guard.retain(|_, s| now.duration_since(s.last_used) < IDLE_TTL);
        while guard.len() >= MAX_IDLE_SESSIONS {
            let oldest = guard
                .iter()
                .min_by_key(|(_, s)| s.last_used)
                .map(|(k, _)| k.clone());
            if let Some(oldest_key) = oldest {
                guard.remove(&oldest_key);
            } else {
                break;
            }
        }
        guard.insert(key, session);
    }

    pub async fn send(
        &self,
        input: &ModelInput,
        credential: &Credential,
        mut body: Value,
        budget: Option<&Arc<dyn RequestBudget>>,
        audit: &AttemptGuard,
        limits: super::Limits,
    ) -> Result<WsResult, Error> {
        let key = SessionKey::new(input, credential);
        let full_items = body["input"].as_array().cloned().unwrap_or_default();
        let full_hashes: Vec<[u8; 32]> = full_items.iter().map(item_hash).collect();
        let fingerprint = audit.attempt.prefix_fingerprint.clone();

        // Try taking an existing live socket first, otherwise establish a new one.
        let mut session = match self.take(&key).await {
            Some(existing) => existing,
            None => {
                let url = ws_url(&credential.route.endpoint)?;
                let req = build_ws_request(&url, input, credential, &audit.attempt.request_id)?;
                let connect = tokio::time::timeout(
                    Duration::from_secs(15),
                    tokio_tungstenite::connect_async(req),
                )
                .await;
                let (socket, _) = match connect {
                    Ok(Ok(pair)) => pair,
                    // Handshake failure before dispatch: fall back to HTTP SSE.
                    _ => return Ok(WsResult::FallbackToHttp),
                };
                WsSession {
                    socket,
                    last_used: Instant::now(),
                    last_fingerprint: String::new(),
                    last_response_id: None,
                    last_input_hashes: Vec::new(),
                    last_output_count: 0,
                }
            }
        };

        // Construct the `response.create` frame, using incremental
        // `previous_response_id` + tail items when the prefix is unchanged.
        let mut incremental = false;
        if let Some(prev_id) = &session.last_response_id
            && session.last_fingerprint == fingerprint
            && full_hashes.len() > session.last_input_hashes.len() + session.last_output_count
            && full_hashes[..session.last_input_hashes.len()] == session.last_input_hashes[..]
        {
            let tail_start = session.last_input_hashes.len() + session.last_output_count;
            let assistant_slice = &full_items[session.last_input_hashes.len()..tail_start];
            if assistant_slice.iter().all(is_assistant_output_item) {
                body["previous_response_id"] = json!(prev_id);
                body["input"] = Value::Array(full_items[tail_start..].to_vec());
                incremental = true;
            }
        }
        let _ = incremental;
        if let Some(obj) = body.as_object_mut() {
            obj.remove("stream");
            obj.insert("type".into(), json!("response.create"));
        }
        let payload = serde_json::to_string(&body).map_err(|_| failed("invalid_model_request"))?;
        if payload.len() > 96 * 1024 * 1024 {
            return Err(failed("model_input_too_large"));
        }

        if let Some(budget) = budget {
            limits
                .reserve("model_budget_timeout", budget.reserve())
                .await?;
        }
        audit
            .dispatched
            .store(true, std::sync::atomic::Ordering::Release);
        let dispatch_started = Instant::now();
        if session.socket.send(WsMessage::Text(payload)).await.is_err() {
            return Err(failed("model_connection_failed"));
        }
        audit
            .timing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .headers_ms = Some(dispatch_started.elapsed().as_secs_f64() * 1000.);

        let stream_started = Instant::now();
        let mut assembly = stream::Assembly::new(audit.started);
        // Pings keep the socket open; only model events move this clock.
        let mut watchdog =
            super::watchdog::Watchdog::start(limits, super::reasoning_requested(input));
        while !assembly.done {
            let next = tokio::time::timeout_at(watchdog.deadline(), session.socket.next()).await;
            let frame = match next {
                Ok(Some(Ok(msg))) => msg,
                Ok(None) | Ok(Some(Err(_))) => return Err(failed("stream_interrupted")),
                Err(_) => return Err(watchdog.expired()),
            };
            match frame {
                WsMessage::Text(text) => {
                    let value: Value =
                        serde_json::from_str(&text).map_err(|_| failed("invalid_stream_json"))?;
                    let result = assembly.event(input, Protocol::Responses, value);
                    *audit.partial.lock().unwrap_or_else(|e| e.into_inner()) =
                        assembly.partial_usage(Protocol::Responses);
                    {
                        let mut timing = audit.timing.lock().unwrap_or_else(|e| e.into_inner());
                        timing.first_content_ms = assembly.first_content_ms;
                        timing.first_text_ms = assembly.first_token_ms;
                        timing.stream_ms = Some(stream_started.elapsed().as_secs_f64() * 1000.);
                    }
                    result?;
                    watchdog.observe(assembly.progress);
                }
                WsMessage::Ping(data) => {
                    let _ = session.socket.send(WsMessage::Pong(data)).await;
                }
                WsMessage::Pong(_) => {}
                WsMessage::Close(_) => {
                    if !assembly.done {
                        return Err(failed("stream_interrupted"));
                    }
                    break;
                }
                WsMessage::Binary(_) | WsMessage::Frame(_) => {
                    return Err(failed("invalid_stream_json"));
                }
            }
        }

        let response_id = assembly.response_id.clone();
        let output_count = assembly.output_item_count();
        let output = assembly.finish(input, credential, audit.attempt.request_id.clone())?;

        session.last_fingerprint = fingerprint;
        session.last_response_id = response_id;
        session.last_input_hashes = full_hashes;
        session.last_output_count = output_count;
        self.put(key, session).await;

        Ok(WsResult::Completed(Box::new(output)))
    }
}
