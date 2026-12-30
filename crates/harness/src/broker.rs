//! One account affinity and health authority for roots and their children.
use crate::{Error, Message, Messages, ModelInput, ModelOutput};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Connection {
    pub id: String,
    pub authorized: bool,
    pub preferred: bool,
}
#[derive(Debug, Clone)]
pub enum Health {
    Exhausted { resets_at: Option<u64> },
    Authentication,
    Disconnected,
}
#[async_trait]
pub trait BrokerHost: Send + Sync {
    async fn connections(&self, input: &ModelInput) -> Result<Vec<Connection>, Error>;
    async fn request(&self, connection_id: &str, input: ModelInput) -> Result<ModelOutput, Error>;
    fn switched(&self, root_id: &str, previous: Option<&str>, next: &str);
    fn now(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64
    }
}
#[derive(Default)]
struct State {
    health: HashMap<String, Health>,
    affinity: HashMap<String, String>,
}
pub struct AccountBroker {
    host: Arc<dyn BrokerHost>,
    state: Mutex<State>,
}
impl AccountBroker {
    pub fn new(host: Arc<dyn BrokerHost>) -> Self {
        Self {
            host,
            state: Mutex::new(State::default()),
        }
    }
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn invalidate(&self, id: String, health: Health) {
        self.state().health.insert(id, health);
    }
    pub fn remove_root(&self, id: &str) {
        self.state().affinity.remove(id);
    }
    pub fn forget(&self, id: &str) {
        let mut state = self.state();
        state.health.remove(id);
        state.affinity.retain(|_, active| active != id);
    }
    pub async fn request(&self, input: ModelInput) -> Result<ModelOutput, Error> {
        let mut attempted = HashSet::new();
        let mut physical = 0;
        let mut retries = Retries::default();
        loop {
            if input.cancel.is_cancelled() {
                return Err(Error::Interrupted);
            }
            let connections = self.host.connections(&input).await?;
            let (connection, previous) = {
                let mut state = self.state();
                let now = self.host.now();
                state
                    .health
                    .retain(|_, h| !matches!(h,Health::Exhausted{resets_at:Some(at)} if *at<=now));
                let eligible = connections
                    .iter()
                    .filter(|c| {
                        c.authorized
                            && !attempted.contains(&c.id)
                            && !state.health.contains_key(&c.id)
                    })
                    .collect::<Vec<_>>();
                let previous = state.affinity.get(&input.root_id).cloned();
                let connection = eligible
                    .iter()
                    .copied()
                    .find(|c| Some(&c.id) == previous.as_ref())
                    .or_else(|| eligible.iter().copied().find(|c| c.preferred))
                    .or_else(|| eligible.first().copied())
                    .ok_or(Error::AccountsUnavailable)?
                    .clone();
                state
                    .affinity
                    .insert(input.root_id.clone(), connection.id.clone());
                (connection, previous)
            };
            attempted.insert(connection.id.clone());
            if previous.as_deref() != Some(&connection.id) {
                self.host
                    .switched(&input.root_id, previous.as_deref(), &connection.id);
            }
            retries.transport = 0;
            loop {
                if physical > 0 {
                    reserve(input.budget.as_ref()).await?;
                }
                physical += 1;
                if input.cancel.is_cancelled() {
                    return Err(Error::Interrupted);
                }
                let mut portable = input.clone();
                portable.retry_index = physical - 1;
                if input
                    .messages
                    .iter()
                    .any(|message| requires_portable(message, &connection.id, &input.model))
                {
                    portable.messages = Arc::new(
                        input
                            .messages
                            .iter()
                            .map(|message| {
                                if requires_portable(message, &connection.id, &input.model) {
                                    portable_history(std::slice::from_ref(message))
                                        .pop()
                                        .unwrap()
                                } else {
                                    message.clone()
                                }
                            })
                            .collect(),
                    );
                }
                // Replaying an attempt after visible text/thinking would append a
                // second answer to the same segment. Only retry before output.
                let emitted = Arc::new(AtomicBool::new(false));
                observe_emission(&mut portable, &emitted);
                let result = tokio::select! {biased;_=input.cancel.cancelled()=>return Err(Error::Interrupted),result=self.host.request(&connection.id,portable)=>result};
                match result {
                    Ok(result) => return Ok(result),
                    Err(Error::Model { code, .. })
                        if code == "subscription_sharing_usage_limit_exceeded" =>
                    {
                        self.invalidate(
                            connection.id.clone(),
                            Health::Exhausted { resets_at: None },
                        );
                        break;
                    }
                    Err(
                        error @ Error::Model {
                            status: Some(401), ..
                        },
                    ) => {
                        self.invalidate(connection.id.clone(), Health::Authentication);
                        return Err(error);
                    }
                    Err(Error::Model { ref code, status }) if !emitted.load(Ordering::Acquire) => {
                        let Some(wait) = retries.next(code, status) else {
                            return Err(Error::Model {
                                code: code.clone(),
                                status,
                            });
                        };
                        wait.pause(&input).await?;
                    }
                    Err(error) => return Err(error),
                }
            }
        }
    }
}
/// Retries after a transport failure, per account. Each one is a new request.
pub const TRANSPORT_RETRIES: u32 = 2;
/// Retries after a stall, per request: a model that stopped responding is
/// asked once more, then the turn ends with a visible failure. Each stall
/// already waited out a full progress bound, so a second retry would leave
/// the chat silent for minutes (SILENT-5).
pub const STALL_RETRIES: u32 = 1;
/// The model stopped responding: no headers, no bytes, or bytes without any
/// model event within the transport's bounds ([`crate::transport::Limits`]).
/// `managed_inference_` codes match too.
pub fn stall(code: &str) -> bool {
    matches!(
        code.strip_prefix("managed_inference_").unwrap_or(code),
        "model_headers_timeout" | "model_stream_timeout" | "model_stalled"
    )
}
/// Reserves one request of the turn's budget, bounded like every other wait
/// on the model path ([`crate::transport::Limits::reservation`]).
pub async fn reserve(budget: &dyn crate::RequestBudget) -> Result<(), Error> {
    crate::transport::Limits::default()
        .reserve("model_budget_timeout", budget.reserve())
        .await
}
/// How long a busy model is asked again before the turn ends. Longer than
/// the minute a provider's rate limit counts over, and than most overloads.
pub const BUSY_LIMIT: Duration = Duration::from_secs(5 * 60);
/// The provider, or the credits gateway before it, has no room for the
/// request right now. Nothing ran and nothing is charged, and waiting is
/// what fixes it. A plan's or a day's limit is not this: it lasts hours.
pub fn busy(code: &str) -> bool {
    matches!(
        code,
        "http_503"
            | "http_529"
            | "overloaded_error"
            | "server_is_overloaded"
            | "slow_down"
            | "rate_limit_exceeded"
            | "rate_limit_error"
            | "throttling_error"
            // Zuse's credits gateway: the provider was busy, or this account
            // has several requests open or many in the last minute.
            | "inference_upstream_busy"
            | "inference_capacity_exceeded"
            | "inference_computer_rate_limit"
            | "inference_owner_active_limit"
            | "inference_owner_rate_limit"
    )
}
/// The connection or stream to the model failed, not the model or the
/// account: replaying the request is safe as long as nothing was shown yet.
/// Refusals (payment, caps, limits, sign-in) never match.
fn transport_failure(code: &str, status: Option<u16>) -> bool {
    matches!(status, Some(500 | 502 | 503 | 504))
        || matches!(
            code,
            "model_connection_failed"
                | "model_headers_timeout"
                | "model_stream_timeout"
                | "model_stalled"
                | "stream_interrupted"
                | "subscription_sharing_unavailable"
        )
}
/// The one rule for asking a model again, for every way a request is paid.
/// A failure in transport is asked again quickly and at most
/// [`TRANSPORT_RETRIES`] times. A busy model is asked again more and more
/// slowly, for up to [`BUSY_LIMIT`].
#[derive(Default)]
pub struct Retries {
    transport: u32,
    stalls: u32,
    busy: u32,
    waited: Duration,
}
/// The wait before a request is asked again.
#[derive(Debug, PartialEq, Eq)]
pub struct Wait {
    pub time: Duration,
    pub busy: bool,
}
impl Retries {
    /// The wait after this failure, or `None` when it is final. Only for a
    /// request that has shown nothing yet ([`observe_emission`]).
    pub fn next(&mut self, code: &str, status: Option<u16>) -> Option<Wait> {
        if busy(code) {
            // 1, 2, 4, 8, 16 seconds, then every 30.
            let time = Duration::from_secs((1 << self.busy.min(5)).min(30));
            if self.waited + time > BUSY_LIMIT {
                return None;
            }
            self.busy += 1;
            self.waited += time;
            return Some(Wait { time, busy: true });
        }
        let stalled = stall(code);
        if !transport_failure(code, status)
            || self.transport == TRANSPORT_RETRIES
            || (stalled && self.stalls == STALL_RETRIES)
        {
            return None;
        }
        let time = Duration::from_millis(250 * (1 << self.transport));
        self.transport += 1;
        self.stalls += u32::from(stalled);
        Some(Wait { time, busy: false })
    }
}
impl Wait {
    /// Waits, saying so while the model is busy, unless the turn is stopped.
    pub async fn pause(&self, input: &ModelInput) -> Result<(), Error> {
        if self.busy {
            (input.busy)();
        }
        // Computers that were refused together don't all come back together.
        let spread = 75 + (uuid::Uuid::new_v4().as_u128() % 26) as u32;
        tokio::select! {biased;
            _ = input.cancel.cancelled() => Err(Error::Interrupted),
            _ = tokio::time::sleep(self.time * spread / 100) => Ok(()),
        }
    }
}
/// Wraps `input`'s text and thinking callbacks so `emitted` turns true once
/// anything visible reached the user. A retry after that would append a
/// second answer to the same segment.
pub fn observe_emission(input: &mut ModelInput, emitted: &Arc<AtomicBool>) {
    let text = input.text.clone();
    let seen = emitted.clone();
    input.text = Arc::new(move |delta| {
        if !delta.is_empty() {
            seen.store(true, Ordering::Release);
        }
        text(delta);
    });
    let thinking = input.thinking.clone();
    let seen = emitted.clone();
    input.thinking = Arc::new(move |delta| {
        if !delta.is_empty() {
            seen.store(true, Ordering::Release);
        }
        thinking(delta);
    });
}
/// Never send account-bound encrypted reasoning or provider item ids to another
/// account. Tool outcomes and user intent remain portable.
fn requires_portable(message: &Message, connection: &str, model: &str) -> bool {
    let origin = message.metadata.get("zuseOrigin");
    let compatible = origin.is_some_and(|o| {
        o["connection"] == connection && o["model"] == crate::transport::model_name(model)
    });
    !compatible
        && (message.metadata.contains_key("providerOptions")
            || message.content.as_array().is_some_and(|parts| {
                parts
                    .iter()
                    .any(|p| p["type"] == "reasoning" || p.get("providerOptions").is_some())
            }))
}
pub fn portable_history(messages: &[Message]) -> Messages {
    messages
        .iter()
        .cloned()
        .map(|mut m| {
            let private_metadata =
                m.metadata.contains_key("providerOptions") || m.metadata.contains_key("zuseOrigin");
            let private_content = m.content.as_array().is_some_and(|parts| {
                parts.iter().any(|part| {
                    part["type"] == "reasoning" || part.get("providerOptions").is_some()
                })
            });
            if private_metadata {
                m.metadata.remove("providerOptions");
                m.metadata.remove("zuseOrigin");
            }
            if private_content && let Some(parts) = m.content.as_array_mut() {
                parts.retain(|p| p["type"] != "reasoning");
                for part in parts {
                    if let Some(map) = part.as_object_mut() {
                        map.remove("providerOptions");
                    }
                }
            }
            m
        })
        .collect()
}
