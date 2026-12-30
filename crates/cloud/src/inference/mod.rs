//! Zuse-managed inference. The upstream key never reaches a client or a log.
mod catalog;
mod chat;
mod ledger;
mod lifecycle;
pub(crate) mod relay;
mod route;
mod stream;
#[cfg(test)]
pub(crate) mod tests;
use crate::runtime::workload_secrets::InferenceGrant;
use crate::{error::ApiError, routes::AppState, store::Store};
use axum::{
    Json,
    body::Body,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
pub use catalog::Model;
use catalog::Tokens;
use futures::StreamExt;
use ledger::{Admission, Ledger, Usage};
pub(crate) use lifecycle::CONSUMER_IDLE;
pub use route::{CLOUD_ONLY, PLAN_ONLY, PLAN_UNAVAILABLE, PlanCredential, PlanUpstream};
use route::{Covered, Route};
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
use zuse_protocol::model_offer::Placement;
/// The request table and its later columns, for tests that build it alone.
pub const MIGRATION: &str = concat!(
    include_str!("../../migrations/0095_managed_inference.sql"),
    "\n",
    include_str!("../../migrations/0112_inference_plan_requests.sql"),
);
/// Holds the 5 MB of pictures a computer sends at most, and the text beside it.
/// A computer sends at most `INFERENCE_LIMIT`, in one frame of this size.
pub const BODY_LIMIT: usize = zuse_protocol::cloud_gateway::MAX_PAYLOAD;

struct AdmittedRequest {
    owner: String,
    id: String,
    chat: String,
    model: Model,
    /// Runs on the account's plan: verified usage is recorded, never charged.
    plan: bool,
    /// The credits held, and so the most it is charged.
    estimate: i64,
    /// Its input tokens as counted here ([`catalog::likely_input`]).
    likely_input: u64,
}
impl AdmittedRequest {
    /// What a reply that ends before its last event is charged. Its reader
    /// stopped it: what the provider bills us for it, the input and what was
    /// written until then. Nothing (`None`) when nothing was written yet, or
    /// when the reader was lost.
    async fn cut(
        &self,
        ledger: &dyn Ledger,
        written: &stream::Accounting,
        stopped: &Stopped,
    ) -> Option<Usage> {
        if !stopped.get() || written.written == 0 {
            return None;
        }
        // Without its last event nobody says what was read from the cache. It
        // is what the chat's last request sent: this one repeats that.
        let cached = if self.plan || self.model.cache.is_none() {
            0
        } else {
            let kept = ledger.kept(&self.owner, &self.chat, &self.model.id).await;
            kept.unwrap_or(0).min(self.likely_input)
        };
        self.usage(Tokens {
            input: self.likely_input,
            cached,
            written: 0,
            output: catalog::likely_tokens(written.written),
        })
        .map(|usage| Usage {
            charge_micros: usage.charge_micros.min(self.estimate),
            ..usage
        })
    }
    /// A plan request records its usage and charges nothing.
    fn usage(&self, tokens: Tokens) -> Option<Usage> {
        let charge_micros = if self.plan {
            0
        } else {
            self.model.cost(tokens).ok()?
        };
        Some(Usage {
            input_tokens: tokens.input,
            output_tokens: tokens.output,
            charge_micros,
        })
    }
}

pub struct Inference {
    key: Zeroizing<String>,
    models: Vec<Model>,
    accounts: Option<std::collections::BTreeSet<String>>,
    endpoint: String,
    /// The provider asked over chat for open models ([`chat`]).
    chat_provider: &'static str,
    http: reqwest::Client,
    slots: Arc<Semaphore>,
    /// How long the relay waits for its consumer to take the next chunk
    /// before it counts the consumer as gone ([`lifecycle::CONSUMER_IDLE`]).
    consumer_idle: Duration,
    /// Serves the models an account's plan covers ([`route`]).
    plan: Option<Arc<dyn PlanUpstream>>,
}
/// The credit models a new chat may start on.
#[derive(Default)]
pub(crate) struct LaunchCredits {
    pub catalog: Option<zuse_protocol::cloud_catalog::CloudAgentModels>,
    /// A plan-only model may be missing only because the plan could not be
    /// read just now.
    pub unread: bool,
}
/// The models this service pays for: on credits, and the plan that covers some
/// of them. A process that takes, prepares or starts a message decides with
/// them whether it may run, so [`crate::runtime::RuntimeControl::open`] asks
/// for them, and every such process reads the same settings (`runtime.env`,
/// `infra/cloud/single-host/compose.yaml`). A process without them refuses
/// each message of a chat on credits that it is the first to look at.
#[derive(Clone, Default)]
pub struct Models {
    pub credits: Option<Arc<Inference>>,
    pub plan: Option<Arc<crate::boundless::BoundlessControl>>,
}
impl Models {
    pub fn from_env(pool: sqlx::PgPool) -> anyhow::Result<Self> {
        let plan = crate::boundless::BoundlessControl::from_env(pool)?.map(Arc::new);
        let mut credits = Inference::from_env()?;
        // Plan-covered models of accounts with the add-on run on the plan;
        // every other request stays on credits.
        if let Some(plan) = &plan {
            credits = credits.map(|credits| credits.with_plan(plan.clone()));
        }
        Ok(Self {
            credits: credits.map(Arc::new),
            plan,
        })
    }
}
impl Inference {
    /// No config files or credentials are written. Missing key disables the feature.
    fn from_env() -> anyhow::Result<Option<Self>> {
        let Some(key) = std::env::var(crate::boundless::INFERENCE_KEY_ENV)
            .ok()
            .filter(|k| !k.is_empty())
        else {
            return Ok(None);
        };
        let raw = std::env::var("ZUSE_INFERENCE_MODELS").map_err(|_| {
            anyhow::anyhow!("ZUSE_INFERENCE_MODELS is required when inference is enabled")
        })?;
        let mut models: Vec<Model> = serde_json::from_str(&raw)
            .map_err(|_| anyhow::anyhow!("Invalid ZUSE_INFERENCE_MODELS"))?;
        // A setting of its own: an older server refuses to start with a model
        // field it does not know.
        let raw = std::env::var("ZUSE_INFERENCE_CACHE_PRICES").unwrap_or_else(|_| "{}".into());
        let prices: std::collections::HashMap<String, catalog::CachePrice> =
            serde_json::from_str(&raw)
                .map_err(|_| anyhow::anyhow!("Invalid ZUSE_INFERENCE_CACHE_PRICES"))?;
        for model in &mut models {
            model.cache = prices.get(&model.id).copied();
        }
        let unpriced = models.iter().filter(|model| model.cache.is_none()).count();
        if unpriced > 0 {
            tracing::warn!(
                unpriced,
                "Models without a cache price charge kept text in full"
            );
        }
        let accounts = match std::env::var("ZUSE_INFERENCE_ACCOUNTS") {
            Ok(value) => Some(
                value
                    .split(',')
                    .map(str::trim)
                    .filter(|owner| !owner.is_empty())
                    .map(str::to_owned)
                    .collect(),
            ),
            Err(std::env::VarError::NotPresent) => None,
            Err(error) => return Err(error.into()),
        };
        let mut inference = Self::new(key, models, accounts)?;
        if cfg!(not(feature = "local-acceptance")) {
            inference.endpoint = crate::boundless::inference_url()?;
        }
        Ok(Some(inference))
    }
    pub(crate) fn new(
        key: String,
        models: Vec<Model>,
        accounts: Option<std::collections::BTreeSet<String>>,
    ) -> anyhow::Result<Self> {
        anyhow::ensure!(
            !key.is_empty() && !models.is_empty() && models.len() <= 512,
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
            #[cfg(not(feature = "local-acceptance"))]
            endpoint: format!("{}/v1/responses", crate::boundless::DEFAULT_API_URL),
            #[cfg(feature = "local-acceptance")]
            endpoint: crate::local_acceptance::fixture_url("/fixture-models/v1/responses")?,
            chat_provider: chat::PROVIDER,
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(10))
                .read_timeout(lifecycle::READ_IDLE)
                .build()?,
            slots: Arc::new(Semaphore::new(32)),
            consumer_idle: lifecycle::CONSUMER_IDLE,
            plan: None,
        })
    }
    pub(crate) fn authorize(&self, owner: &str) -> Result<(), ApiError> {
        if self
            .accounts
            .as_ref()
            .is_none_or(|accounts| accounts.contains(owner))
        {
            Ok(())
        } else {
            Err(ApiError::forbidden("managed_inference_not_enabled"))
        }
    }
    /// The Zuse-credit models a chat for `owner` may run: the plan's models
    /// narrowed by the workspace model policy.
    pub(crate) async fn launch_catalog(
        &self,
        connection: &mut sqlx::PgConnection,
        owner: &str,
        plan: &Covered,
    ) -> Result<LaunchCredits, ApiError> {
        self.catalog(connection, owner, plan, true).await
    }
    /// Every Zuse-credit model the plan offers, ignoring the workspace model
    /// policy, so the policy editor can allow models the policy excludes.
    /// Never used to run a chat.
    pub(crate) async fn policy_catalog(
        &self,
        connection: &mut sqlx::PgConnection,
        owner: &str,
        plan: &Covered,
    ) -> Result<Option<zuse_protocol::cloud_catalog::CloudAgentModels>, ApiError> {
        Ok(self.catalog(connection, owner, plan, false).await?.catalog)
    }
    async fn catalog(
        &self,
        connection: &mut sqlx::PgConnection,
        owner: &str,
        plan: &Covered,
        apply_policy: bool,
    ) -> Result<LaunchCredits, ApiError> {
        if self.authorize(owner).is_err()
            || !credit_eligible(connection, owner, chrono::Utc::now().timestamp_millis()).await?
        {
            return Ok(LaunchCredits::default());
        }
        let allowed = if apply_policy {
            workspace_allowed_models(connection, owner).await?
        } else {
            vec![]
        };
        let (offered, unread) = self.offered_now(plan, &allowed, Placement::Cloud);
        let models: Vec<_> = offered
            .into_iter()
            .map(|(model, unlimited)| model.launch_model(unlimited))
            .collect();
        let catalog =
            (!models.is_empty()).then_some(zuse_protocol::cloud_catalog::CloudAgentModels {
                id: zuse_protocol::HarnessId::Zuse,
                name: "Zuse".into(),
                default_model: String::new(),
                models,
            });
        Ok(LaunchCredits { catalog, unread })
    }
    /// The models a chat on `owner`'s own computer may run: only those the
    /// account's plan covers, narrowed by the workspace model policy
    /// ([`zuse_protocol::model_offer::offered`] with [`Placement::Local`]).
    /// Never a credit model.
    pub(crate) async fn local_catalog(
        &self,
        connection: &mut sqlx::PgConnection,
        owner: &str,
        plan: &Covered,
    ) -> Result<Vec<Model>, ApiError> {
        if self.authorize(owner).is_err() {
            return Ok(vec![]);
        }
        let allowed = workspace_allowed_models(connection, owner).await?;
        Ok(self.local_offer(plan, &allowed))
    }
    fn local_offer(&self, plan: &Covered, allowed: &[String]) -> Vec<Model> {
        self.offered(plan, allowed, Placement::Local)
            .into_iter()
            .map(|(model, _)| model.clone())
            .collect()
    }
    /// A request from a cloud computer: any credit model, on the plan when
    /// it covers the model, else on credits.
    async fn execute(
        self: Arc<Self>,
        ledger: Arc<dyn Ledger>,
        owner: String,
        id: String,
        chat: String,
        body: Value,
        workload: Option<&InferenceGrant>,
    ) -> Result<Response, ApiError> {
        self.serve(ledger, owner, id, chat, body, workload, Placement::Cloud)
            .await
    }
    /// A request from the user's own computer: only a plan-covered model,
    /// only on the plan. Credit models are refused before anything is held.
    async fn execute_local(
        self: Arc<Self>,
        ledger: Arc<dyn Ledger>,
        owner: String,
        id: String,
        chat: String,
        body: Value,
    ) -> Result<Response, ApiError> {
        self.serve(ledger, owner, id, chat, body, None, Placement::Local)
            .await
    }
    #[allow(clippy::too_many_arguments)]
    async fn serve(
        self: Arc<Self>,
        ledger: Arc<dyn Ledger>,
        owner: String,
        id: String,
        chat: String,
        body: Value,
        workload: Option<&InferenceGrant>,
        placement: Placement,
    ) -> Result<Response, ApiError> {
        self.authorize(&owner)?;
        let (mut body, model, estimate) = catalog::prepare(body, &self.models)?;
        let pictures = catalog::pictures(&body["input"]);
        let (plan, endpoint, bearer) = match self.route(&owner, &model, placement).await? {
            Route::Credits => {
                body["model"] = json!(model.upstream());
                (false, self.endpoint.clone(), self.key.clone())
            }
            Route::Plan(credential) => {
                // Name the billing owner upstream, so a shared team key's
                // usage can still be told apart per account.
                body["user"] = json!(&owner);
                body["model"] = json!(credential.model);
                (true, credential.endpoint, credential.key)
            }
        };
        let asked = body["model"].as_str().unwrap_or_default();
        let (over_chat, endpoint) = match chat::endpoint(self.chat_provider, &endpoint, asked) {
            Some(endpoint) => {
                body = chat::request(&body);
                (true, endpoint)
            }
            None => (false, endpoint),
        };
        let permit = self.slots.clone().try_acquire_owned().map_err(|_| {
            ApiError::new(StatusCode::TOO_MANY_REQUESTS, "inference_capacity_exceeded")
        })?;
        let bytes = serde_json::to_vec(&body)
            .map_err(|_| ApiError::bad_request("invalid_inference_request"))?;
        let likely_input = catalog::likely_input(bytes.len() as u64, pictures);
        ledger
            .admit(Admission {
                owner: &owner,
                id: &id,
                chat: &chat,
                model: &model,
                estimate,
                workload,
                plan,
            })
            .await?;
        let (sender, receiver) = mpsc::channel::<Result<axum::body::Bytes, std::io::Error>>(8);
        let response_id = id.clone();
        let request = AdmittedRequest {
            owner,
            id,
            chat,
            model,
            plan,
            estimate,
            likely_input,
        };
        let stopped = Stopped::default();
        let reader_stopped = stopped.clone();
        // Own dispatch after durable admission even if the caller disconnects. A bounded
        // deadline ends the stream; a consumer that is gone cancels it (see `run`).
        let forwarding_failed = Arc::new(AtomicBool::new(false));
        let failed = forwarding_failed.clone();
        tokio::spawn(async move {
            let result = tokio::time::timeout(
                lifecycle::STREAM_DEADLINE,
                self.run(
                    ledger.clone(),
                    &request,
                    Upstream {
                        endpoint: &endpoint,
                        bearer: &bearer,
                        over_chat,
                    },
                    bytes,
                    &sender,
                    &failed,
                    &reader_stopped,
                ),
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
                    // Nobody took the reply, and nothing of it is charged:
                    // the credits held for it are free again now, not when
                    // their hold runs out.
                    Err(error) if consumer_gone(&error) => {
                        let _ = ledger.reconcile(&request.owner, &request.id).await;
                        let _ = ledger.release(&request.owner, &request.id).await;
                        return;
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
        let mut response = (
            [
                ("content-type", "text/event-stream"),
                ("cache-control", "no-store"),
                ("x-accel-buffering", "no"),
                ("x-zuse-request-id", response_id.as_str()),
            ],
            Body::from_stream(stream),
        )
            .into_response();
        response.extensions_mut().insert(stopped);
        Ok(response)
    }
    #[allow(clippy::too_many_arguments)]
    async fn run(
        &self,
        ledger: Arc<dyn Ledger>,
        request: &AdmittedRequest,
        upstream: Upstream<'_>,
        body: Vec<u8>,
        sender: &mpsc::Sender<Result<axum::body::Bytes, std::io::Error>>,
        forwarding_failed: &AtomicBool,
        stopped: &Stopped,
    ) -> Result<Option<Usage>, ApiError> {
        let AdmittedRequest {
            owner, id, model, ..
        } = request;
        let over_chat = upstream.over_chat;
        let gone = || ApiError::unavailable(CONSUMER_GONE);
        let response = self
            .http
            .post(upstream.endpoint)
            .bearer_auth(upstream.bearer.as_str())
            .header("content-type", "application/json")
            .header("accept", "text/event-stream")
            .header("x-client-request-id", id.as_str())
            .body(body)
            .send();
        // Whatever upstream is waited for, a consumer that goes away ends the
        // wait, and dropping the request cuts it.
        let response = tokio::select! { biased;
            () = sender.closed() => return Err(gone()),
            response = response => response
                .map_err(|_| ApiError::unavailable("inference_upstream_unreachable"))?,
        };
        if let Some(upstream) = response
            .headers()
            .get("x-request-id")
            .and_then(|v| v.to_str().ok())
            .filter(|s| s.len() <= 256)
        {
            ledger.upstream_id(owner, id, upstream).await?;
        }
        if !response.status().is_success() {
            tracing::warn!(
                status = response.status().as_u16(),
                model = %model.id,
                request = %id,
                "Model provider refused a request"
            );
            // Only explicit request/auth/payment rejection proves no
            // generation was admitted. Provider billing details never reach
            // the chat: a 402 is its own code, nothing more.
            let status = response.status().as_u16();
            if let Some(code) = rejection_code(status, &refusal(response).await) {
                ledger.release(owner, id).await?;
                let event = format!(
                    "event: error\ndata: {{\"type\":\"error\",\"error\":{{\"code\":\"{code}\"}}}}\n\n"
                );
                let _ = sender.try_send(Ok(event.into()));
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
        let mut reply = over_chat.then(chat::Reply::default);
        loop {
            let chunk = tokio::select! { biased;
                () = sender.closed() => return request.cut(&*ledger, &accounting, stopped).await.ok_or_else(gone).map(Some),
                chunk = stream.next() => chunk,
            };
            let Some(chunk) = chunk else {
                break;
            };
            let chunk = chunk.map_err(|_| ApiError::unavailable("inference_stream_interrupted"))?;
            let chunk = match &mut reply {
                Some(reply) => accounting.push(&reply.push(&chunk)?)?,
                None => accounting.push(&chunk)?,
            };
            let chunk = axum::body::Bytes::from(chunk);
            if !chunk.is_empty() {
                // Backpressure, never a drop: upstream is read only as fast as the
                // consumer takes chunks, so a slow consumer still gets the whole
                // reply. A consumer that is gone (disconnected, or idle past
                // `consumer_idle`) cancels upstream by dropping its stream here.
                // Nothing it was not sent is charged (`AdmittedRequest::cut`).
                match tokio::time::timeout(self.consumer_idle, sender.send(Ok(chunk))).await {
                    Ok(Ok(())) => {}
                    Ok(Err(_)) => {
                        return request
                            .cut(&*ledger, &accounting, stopped)
                            .await
                            .ok_or_else(gone)
                            .map(Some);
                    }
                    Err(_) => {
                        forwarding_failed.store(true, Ordering::Release);
                        return Err(ApiError::unavailable(CONSUMER_IDLE_CODE));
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
        Ok(accounting.usage.and_then(|tokens| request.usage(tokens)))
    }
}

const CONSUMER_GONE: &str = "inference_consumer_gone";
const CONSUMER_IDLE_CODE: &str = "inference_consumer_idle";
fn consumer_gone(error: &ApiError) -> bool {
    matches!(error.code, CONSUMER_GONE | CONSUMER_IDLE_CODE)
}

/// Set by whoever hands a reply on when its reader ended it (a Stop), before
/// letting go of the response that carries this. A reply let go of without it
/// lost its reader to a broken connection.
#[derive(Clone, Default)]
struct Stopped(Arc<AtomicBool>);
impl Stopped {
    fn set(&self) {
        self.0.store(true, Ordering::Release);
    }
    fn get(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

/// Where `run` sends one request, decided by [`Inference::route`].
struct Upstream<'a> {
    endpoint: &'a str,
    bearer: &'a Zeroizing<String>,
    /// The endpoint speaks chat, not `/responses`.
    over_chat: bool,
}

pub(crate) use crate::billing::workspace_plan::{credit_eligible, require_credit_eligible};

async fn workspace_allowed_models(
    connection: &mut sqlx::PgConnection,
    owner: &str,
) -> Result<Vec<String>, ApiError> {
    let Some(org) = owner.strip_prefix("organization:") else {
        return Ok(vec![]);
    };
    let policy = crate::routes::workspace_model_controls::policy_in(connection, org).await?;
    Ok(serde_json::from_value(policy["allowedModels"].clone()).unwrap_or_default())
}
fn managed_model_allowed(allowed: &[String], model: &str) -> bool {
    allowed.is_empty()
        || allowed
            .iter()
            .any(|id| id == model || id.strip_prefix("managed/") == Some(model))
}
async fn principal(
    runtime: Option<&crate::runtime::RuntimeControl>,
    headers: &HeaderMap,
    computer: Option<&str>,
) -> Result<InferenceGrant, ApiError> {
    let workload = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split_once(' '))
        .filter(|(scheme, token)| {
            scheme.eq_ignore_ascii_case("bearer")
                && token.starts_with(crate::tickets::INFERENCE_GRANT_PREFIX)
        });
    let Some((_, token)) = workload else {
        return Err(ApiError::unauthorized(
            "managed_inference_cloud_computer_required",
        ));
    };
    if headers.get_all("authorization").iter().count() != 1
        || headers.get_all("x-zuse-workspace").iter().count() > 1
    {
        return Err(ApiError::bad_request("invalid_inference_header"));
    }
    let runtime =
        runtime.ok_or_else(|| ApiError::unauthorized("inference_workload_grant_rejected"))?;
    let computer = computer.ok_or_else(|| ApiError::forbidden("inference_gateway_required"))?;
    let grant = runtime.inference_grant_access(token).await?;
    if grant.computer != computer {
        return Err(ApiError::forbidden("inference_gateway_computer_mismatch"));
    }
    if headers.contains_key("x-zuse-workspace")
        && headers
            .get("x-zuse-workspace")
            .and_then(|scope| scope.to_str().ok())
            != Some(grant.owner.as_str())
    {
        return Err(ApiError::forbidden("inference_workload_scope_mismatch"));
    }
    Ok(grant)
}
pub async fn models(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    models_relay(state.store, state.runtime.as_deref(), headers, None).await
}
pub(crate) async fn models_relay(
    store: Store,
    runtime: Option<&crate::runtime::RuntimeControl>,
    headers: HeaderMap,
    computer: Option<&str>,
) -> Result<Json<Value>, ApiError> {
    let grant = principal(runtime, &headers, computer).await?;
    let owner = grant.owner;
    let Some(inference) = &store.inference else {
        return Ok(Json(json!({"data":[]})));
    };
    inference.authorize(&owner)?;
    let plan = inference.covered(&owner).await;
    let allowed = workspace_allowed_models(&mut *store.pool.acquire().await?, &owner).await?;
    // The runtime of a cloud computer lists these.
    let models: Vec<_> = inference
        .offered(&plan, &allowed, Placement::Cloud)
        .into_iter()
        .map(|(model, _)| model)
        .collect();
    Ok(Json(json!({"data": models, "object":"list"})))
}
pub async fn responses(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Response, ApiError> {
    responses_relay(state.store, state.runtime.as_deref(), headers, body, None).await
}
/// The code an upstream refusal names, or nothing. Only compared with known
/// codes: the rest of the answer never leaves this function.
async fn refusal(response: reqwest::Response) -> String {
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    let read = async {
        while let Some(Ok(chunk)) = stream.next().await {
            body.extend_from_slice(&chunk);
            if body.len() > 64 * 1024 {
                break;
            }
        }
    };
    let _ = tokio::time::timeout(Duration::from_secs(5), read).await;
    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
    body["error"]["code"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}
/// The chat-visible code for an upstream answer that admitted no
/// generation, or `None` when one may have been admitted. `busy` is the only
/// one the computer waits out (`busy` in the harness broker).
pub(crate) fn rejection_code(status: u16, code: &str) -> Option<&'static str> {
    match status {
        402 => Some(zuse_protocol::cloud_catalog::INFERENCE_PAYMENT_REQUIRED),
        429 if code == "service_quota_exceeded" => Some("inference_upstream_quota"),
        429 | 503 | 529 => Some("inference_upstream_busy"),
        400 | 401 | 403 | 404 | 422 => Some("inference_upstream_rejected"),
        _ => None,
    }
}
pub(crate) async fn responses_relay(
    store: Store,
    runtime: Option<&crate::runtime::RuntimeControl>,
    headers: HeaderMap,
    body: Value,
    computer: Option<&str>,
) -> Result<Response, ApiError> {
    let grant = principal(runtime, &headers, computer).await?;
    let owner = grant.owner.clone();
    let inference = store
        .inference
        .clone()
        .ok_or_else(|| ApiError::unavailable("managed_inference_disabled"))?;
    let allowed = workspace_allowed_models(&mut *store.pool.acquire().await?, &owner).await?;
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
            Arc::new(ledger::Database(store)),
            owner,
            id,
            chat,
            body,
            Some(&grant),
        )
        .await
}
/// The Unlimited models a chat on the signed-in member's own computer may
/// run in the selected workspace. Empty, never an error, when the account
/// has no add-on: the device then lists none.
pub async fn local_models(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let access = state
        .access(&headers, crate::access::AccessKind::Content)
        .await?;
    let Some(inference) = &state.store.inference else {
        return Ok(Json(json!({"data":[],"object":"list"})));
    };
    let plan = inference.covered(&access.owner_id).await;
    let mut connection = state.store.pool.acquire().await?;
    let models = inference
        .local_catalog(&mut connection, &access.owner_id, &plan)
        .await?;
    Ok(Json(json!({"data": models, "object":"list"})))
}
/// One request from a chat on the signed-in member's own computer, served
/// on the account's add-on. A credit model is refused with [`CLOUD_ONLY`],
/// so no app version can spend credits from a device.
pub async fn local_responses(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Response, ApiError> {
    let access = state
        .access(&headers, crate::access::AccessKind::Content)
        .await?;
    let owner = access.owner_id;
    let inference = state
        .store
        .inference
        .clone()
        .ok_or_else(|| ApiError::unavailable("managed_inference_disabled"))?;
    let allowed = workspace_allowed_models(&mut *state.store.pool.acquire().await?, &owner).await?;
    if let Some(model) = body["model"].as_str()
        && !managed_model_allowed(&allowed, model)
    {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "workspace_model_not_allowed",
        ));
    }
    let id =
        header(&headers, "x-zuse-request-id")?.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let chat = header(&headers, "x-zuse-chat-id")?.unwrap_or_else(|| id.clone());
    inference
        .execute_local(
            Arc::new(ledger::Database(state.store.clone())),
            owner,
            id,
            chat,
            body,
        )
        .await
}
/// [`local_models`] for a named workspace.
pub async fn workspace_local_models(
    State(state): State<AppState>,
    Path(organization): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    local_models(
        State(state),
        crate::routes::workspace_scoped(headers, &organization)?,
    )
    .await
}
/// [`local_responses`] for a named workspace.
pub async fn workspace_local_responses(
    State(state): State<AppState>,
    Path(organization): Path<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Response, ApiError> {
    local_responses(
        State(state),
        crate::routes::workspace_scoped(headers, &organization)?,
        Json(body),
    )
    .await
}
/// A workspace-scoped alias checks that the grant belongs to the named workspace.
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
/// A workspace-scoped alias checks that the grant belongs to the named workspace.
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
    pub fn with_models(mut self, models: &Models, writer: sqlx::PgPool) -> Self {
        self.boundless = models.plan.clone();
        if let Some(credits) = &models.credits {
            self.inference_writer = Some(writer);
            self.inference = Some(credits.clone());
        }
        self
    }
    #[cfg(test)]
    pub(crate) fn with_inference(self, inference: Inference, writer: sqlx::PgPool) -> Self {
        let models = Models {
            credits: Some(Arc::new(inference)),
            plan: None,
        };
        self.with_models(&models, writer)
    }
}
