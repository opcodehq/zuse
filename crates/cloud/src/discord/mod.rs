//! Cloud Zappers on Discord.
//!
//! One shared Zuse bot serves every Zapper: people tag a role named after the
//! Zapper, and answers are posted under its name ([`shared`]). A Zapper can
//! instead have a bot its owner created; Discord has no API for creating one,
//! so the owner pastes its token. Both use the same gateway connection
//! (Discord only delivers messages over one) and durable request delivery.
mod gateway;
mod http;
mod oauth;
mod shared;
#[cfg(test)]
mod tests;
mod worker;
use crate::{
    access::{Access, AccessKind},
    crypto::MasterKey,
    error::ApiError,
    routes::AppState,
};
use axum::{
    Router,
    extract::DefaultBodyLimit,
    routing::{get, post},
};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::{sync::Arc, time::Duration};
pub(crate) use worker::queue_worker_reply;

pub const MIGRATION: &str = include_str!("../../migrations/0110_discord_zappers.sql");

/// Discord is on only where it was switched on. The shared bot also needs its
/// own settings, see [`shared::Config`].
pub fn enabled() -> bool {
    std::env::var("ZUSE_DISCORD_ENABLED").as_deref() == Ok("true")
}

#[derive(Clone)]
pub struct Discord {
    app: AppState,
    pool: PgPool,
    master: Arc<MasterKey>,
    http: reqwest::Client,
    api_origin: String,
    gateway_origin: String,
    shared: Option<Arc<shared::Config>>,
    /// This process, as a holder of gateway leases.
    holder: String,
}
impl Discord {
    pub async fn connect(app: AppState, pool: PgPool) -> anyhow::Result<Self> {
        anyhow::ensure!(
            app.store.transcripts_enabled(),
            "Discord result delivery requires encrypted transcript storage"
        );
        anyhow::ensure!(
            app.runtime.is_some(),
            "Discord requires cloud runtime control"
        );
        let exists: bool =
            sqlx::query_scalar("SELECT to_regclass('zuse_rust_discord_jobs') IS NOT NULL")
                .fetch_one(&pool)
                .await?;
        anyhow::ensure!(
            exists,
            "Apply 0110_discord_zappers.sql before enabling Discord"
        );
        let shared = shared::Config::from_env()?.map(Arc::new);
        let master = MasterKey::parse(
            &std::env::var("CLOUD_DATA_ENCRYPTION_KEY")
                .or_else(|_| std::env::var("CLOUD_CREDENTIAL_VAULT_KEY"))?,
        )
        .map_err(|_| anyhow::anyhow!("Invalid Discord encryption key"))?;
        Ok(Self {
            app,
            pool,
            master: Arc::new(master),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(15))
                .redirect(reqwest::redirect::Policy::none())
                .user_agent(concat!(
                    "DiscordBot (https://zuse.sh, ",
                    env!("CARGO_PKG_VERSION"),
                    ")"
                ))
                .build()?,
            api_origin: "https://discord.com/api/v10".into(),
            gateway_origin: "wss://gateway.discord.gg".into(),
            shared,
            holder: uuid::Uuid::new_v4().to_string(),
        })
    }
    pub fn router(self) -> Router {
        Router::new()
            .route(
                "/v1/cloud/discord/zappers",
                get(http::get).post(http::change),
            )
            .route("/discord/oauth/start", get(oauth::start))
            .route("/discord/oauth/authorize", post(oauth::authorize))
            .route("/discord/oauth/callback", get(oauth::callback))
            .route(
                "/discord/avatars/{mascot}/{file}",
                get(crate::slack::avatar),
            )
            .layer(DefaultBodyLimit::max(16 * 1024))
            .with_state(self)
    }
    /// Runs the bots' gateway connections and the delivery worker. Replicas
    /// share the bots through leases and the worker through an advisory lock.
    pub fn start(&self) -> tokio::task::JoinHandle<()> {
        let service = self.clone();
        tokio::spawn(async move {
            tokio::join!(
                service.run_shared(),
                service.run_gateways(),
                service.run_worker()
            );
        })
    }
    async fn access(&self, headers: &axum::http::HeaderMap) -> Result<Access, ApiError> {
        self.app.access(headers, AccessKind::Content).await
    }
    async fn cloud_zapper(
        &self,
        access: &Access,
        workspace: &str,
        zapper: &str,
    ) -> Result<zuse_protocol::zappers::Zapper, ApiError> {
        self.app
            .runtime
            .as_ref()
            .ok_or_else(unavailable)?
            .workspace_zappers(workspace, access)
            .await?
            .into_iter()
            .find(|s| s.zapper.id == zapper)
            .map(|s| s.zapper)
            .ok_or_else(|| ApiError::not_found("cloud_zapper_not_found"))
    }
    fn seal<T: Serialize>(&self, context: &str, value: &T) -> Result<String, ApiError> {
        seal(&self.master, context, value)
    }
    fn open<T: for<'de> Deserialize<'de>>(
        &self,
        context: &str,
        value: &str,
    ) -> Result<T, ApiError> {
        open(&self.master, context, value)
    }
    /// One REST call as the bot owning `token`, or without one for addresses
    /// that carry their own.
    async fn api(
        &self,
        token: &str,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, Refusal> {
        let mut request = self
            .http
            .request(method, format!("{}{path}", self.api_origin));
        if !token.is_empty() {
            request = request.header("authorization", format!("Bot {token}"));
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.map_err(|_| Refusal::default())?;
        let status = response.status();
        let bytes = crate::auth::bounded_body(response)
            .await
            .map_err(|_| Refusal::default())?;
        let value: Value = serde_json::from_slice(&bytes).unwrap_or_default();
        if status.is_success() {
            return Ok(value);
        }
        Err(Refusal {
            status: status.as_u16(),
            code: value["code"].as_i64().unwrap_or(0),
            retry_ms: (status.as_u16() == 429).then(|| {
                let seconds = value["retry_after"].as_f64().unwrap_or(60.0);
                (seconds.clamp(1.0, 3600.0) * 1000.0) as i64
            }),
        })
    }
}

/// A REST call Discord refused, or (status 0) one that never got an answer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Refusal {
    status: u16,
    /// Discord's own error code.
    code: i64,
    retry_ms: Option<i64>,
}
impl Refusal {
    const UNKNOWN_CHANNEL: i64 = 10003;
    const UNKNOWN_MESSAGE: i64 = 10008;
    const THREAD_EXISTS: i64 = 160004;
    /// The webhook was deleted, or its token replaced.
    fn webhook_gone(self) -> bool {
        matches!(self.code, 10015 | 50027)
    }
}
impl From<Refusal> for ApiError {
    fn from(refusal: Refusal) -> Self {
        match refusal.status {
            401 => ApiError::bad_request("discord_token_invalid"),
            429 => ApiError::unavailable("discord_rate_limited"),
            _ => unavailable(),
        }
    }
}

/// One request, from the message that made it to its delivered answer.
#[derive(Clone, Serialize, Deserialize)]
struct Event {
    /// The Discord message id, with a suffix when the message asks several
    /// Zappers, or a derived id for a worker report.
    id: String,
    /// The Discord message itself.
    message: String,
    /// Where the message was written.
    channel: String,
    guild: Option<String>,
    user: String,
    author: String,
    text: String,
    /// Mentioned, or written in a direct message: the bot owes an answer.
    addressed: bool,
    has_files: bool,
    /// Where answers go once decided: the thread opened for this request, or
    /// `channel` when no thread could be opened.
    #[serde(default)]
    reply_channel: Option<String>,
    #[serde(default)]
    session: Option<String>,
    #[serde(default)]
    progress_message: Option<String>,
    #[serde(default)]
    result: Option<String>,
    /// The channel whose webhook reaches `reply_channel`; not set in direct
    /// messages, which have none.
    #[serde(default)]
    home_channel: Option<String>,
    /// Who the shared bot answers as.
    #[serde(default)]
    persona: Option<shared::Persona>,
    /// Whether the progress message was posted through the webhook.
    #[serde(default)]
    progress_as_persona: bool,
    /// Zappers offered as buttons when the request named none.
    #[serde(default)]
    choices: Vec<shared::Target>,
    /// `result` explains why nothing ran, so it needs no workspace access.
    #[serde(default)]
    notice: bool,
    /// How many messages of a long result were already posted.
    #[serde(default)]
    sent: usize,
    /// 👀 reaction was placed on the user's message; skip the extra progress reply.
    #[serde(default)]
    acknowledged: bool,
    /// Whether the finished turn succeeded (controls ✅ vs ⚠️ reaction).
    #[serde(default = "default_true")]
    succeeded: bool,
    /// The input request id already posted to Discord as a question.
    #[serde(default)]
    asked: Option<String>,
    /// The user's reply text before wrapping in `ZapperRequest::prompt()`,
    /// kept so a thread reply can answer a pending agent question directly.
    #[serde(default)]
    raw_text: Option<String>,
}
fn default_true() -> bool {
    true
}

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
fn hash(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}
fn invalid() -> ApiError {
    ApiError::bad_request("invalid_discord_request")
}
fn unavailable() -> ApiError {
    ApiError::unavailable("discord_unavailable")
}
fn job_context(bot: &str, id: &str) -> String {
    format!("zuse-discord-job-v1\n{bot}\n{id}")
}
fn bot_context(bot: &str) -> String {
    format!("zuse-discord-bot-v1\n{bot}")
}
fn seal<T: Serialize>(master: &MasterKey, context: &str, value: &T) -> Result<String, ApiError> {
    master
        .seal(
            context.as_bytes(),
            &serde_json::to_vec(value).map_err(|_| invalid())?,
        )
        .map_err(|_| unavailable())
}
fn open<T: for<'de> Deserialize<'de>>(
    master: &MasterKey,
    context: &str,
    value: &str,
) -> Result<T, ApiError> {
    let bytes = master
        .open(context.as_bytes(), value)
        .map_err(|_| unavailable())?;
    serde_json::from_slice(&bytes).map_err(|_| unavailable())
}
/// The engine keeps a completion receipt only for coordinator messages whose
/// id starts with `cloud-slack-`. Staying inside that prefix lets computers
/// on already released runtimes answer Discord too.
fn command_id(bot: &str, event: &str) -> String {
    format!(
        "cloud-slack-discord-{}",
        &hash(&format!("{bot}:{event}"))[..40]
    )
}
