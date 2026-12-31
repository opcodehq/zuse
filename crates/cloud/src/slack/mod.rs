//! First-party Slack ingress and durable delivery alongside the cloud API.
//! This module owns bot credentials; public settings contain identifiers only.
mod alerts;
mod attachments;
mod channel;
mod context;
mod files;
mod formatting;
mod http;
mod interns;
mod links;
mod mentions;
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
pub(crate) use interns::queue_worker_reply;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::{sync::Arc, time::Duration};
use zuse_protocol::slack::ConnectRequest;

pub const MIGRATION: &str = include_str!("../../migrations/0104_slack_workspaces.sql");
/// Historical manual entry point, also included in [`MIGRATION`].
pub const LINKS_MIGRATION: &str = include_str!("../../migrations/0010_slack_links.sql");
/// The bot scopes Zuse asks Slack for. Installs granted fewer (or recorded
/// none) need a reconnect before every feature works.
pub(super) const BOT_SCOPES: &[&str] = &[
    "app_mentions:read",
    "chat:write",
    "im:history",
    "im:read",
    "users:read",
    "channels:read",
    "channels:history",
    "groups:read",
    "groups:history",
    "channels:join",
    "chat:write.public",
    "chat:write.customize",
    "reactions:write",
    "files:write",
    "files:read",
];
/// The [`BOT_SCOPES`] an install lacks. `None` is an install from before
/// scopes were recorded: nothing is known to be granted.
pub(super) fn missing_scopes(granted: Option<&str>) -> Vec<&'static str> {
    let granted: Vec<&str> = granted
        .map(|g| g.split(',').map(str::trim).collect())
        .unwrap_or_default();
    BOT_SCOPES
        .iter()
        .copied()
        .filter(|scope| !granted.contains(scope))
        .collect()
}
pub struct Config {
    signing_secret: String,
    client_id: String,
    client_secret: String,
    redirect_uri: String,
    /// Copies files people attach into their chat's storage.
    copier: Option<attachments::Copier>,
}
impl Config {
    pub fn from_env() -> anyhow::Result<Option<Self>> {
        if std::env::var("ZUSE_SLACK_ENABLED").as_deref() != Ok("true") {
            return Ok(None);
        }
        let get = |name| {
            std::env::var(name)
                .ok()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| anyhow::anyhow!("{name} is required for Slack"))
        };
        let redirect_uri = get("ZUSE_SLACK_REDIRECT_URI")?;
        let url = reqwest::Url::parse(&redirect_uri)?;
        anyhow::ensure!(
            url.scheme() == "https"
                && url.path() == "/slack/oauth/callback"
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none(),
            "Slack requires an HTTPS /slack/oauth/callback URL"
        );
        Ok(Some(Self {
            signing_secret: get("SLACK_SIGNING_SECRET")?,
            client_id: get("SLACK_CLIENT_ID")?,
            client_secret: get("SLACK_CLIENT_SECRET")?,
            redirect_uri,
            copier: attachments::Copier::from_env()?,
        }))
    }
    /// The origin people open to connect Slack, registered with the Slack app.
    pub fn public_base(&self) -> &str {
        self.redirect_uri.trim_end_matches("/slack/oauth/callback")
    }
}
#[derive(Clone)]
pub struct Slack {
    app: AppState,
    pool: PgPool,
    /// The worker's cross-replica lock: a session lock held for a delivery
    /// step without holding any connection (see `crate::db::session_lock`).
    locks: Arc<crate::db::session_lock::SessionLocks>,
    /// The worker lock's key in this pool's schema.
    lock_key: crate::db::session_lock::SchemaKey,
    swept: crate::db::Every,
    master: Arc<MasterKey>,
    config: Arc<Config>,
    http: reqwest::Client,
    api_origin: String,
    retry_after: Arc<std::sync::atomic::AtomicI64>,
    /// Who is told about operator alerts, if anyone.
    operator: Option<Arc<alerts::Operator>>,
}
impl Slack {
    pub async fn connect(app: AppState, config: Config, pool: PgPool) -> anyhow::Result<Self> {
        anyhow::ensure!(
            app.store.transcripts_enabled(),
            "Slack result delivery requires encrypted transcript storage"
        );
        anyhow::ensure!(
            app.runtime.as_ref().is_some_and(|r| r.creation_enabled()),
            "Slack requires cloud creation and runtime control"
        );
        let exists: bool =
            sqlx::query_scalar("SELECT to_regclass('zuse_rust_slack_jobs') IS NOT NULL AND to_regclass('zuse_rust_slack_installs') IS NOT NULL AND to_regclass('zuse_rust_slack_members') IS NOT NULL AND to_regclass('zuse_rust_slack_oauth') IS NOT NULL AND to_regclass('zuse_rust_slack_pending') IS NOT NULL AND to_regclass('zuse_rust_slack_threads') IS NOT NULL")
                .fetch_one(&pool)
                .await?;
        anyhow::ensure!(
            exists,
            "Apply 0104_slack_workspaces.sql before enabling Slack"
        );
        let links: bool =
            sqlx::query_scalar("SELECT to_regclass('zuse_rust_slack_links') IS NOT NULL AND to_regclass('zuse_rust_slack_link_posts') IS NOT NULL AND to_regclass('zuse_rust_slack_inbox') IS NOT NULL")
                .fetch_one(&pool)
                .await?;
        anyhow::ensure!(
            links,
            "Apply 0104_slack_workspaces.sql before enabling Slack"
        );
        let scoped: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM information_schema.columns WHERE table_schema=current_schema() AND table_name='zuse_rust_slack_installs' AND column_name='scope_owner')").fetch_one(&pool).await?;
        anyhow::ensure!(
            scoped,
            "Apply 0104_slack_workspaces.sql before enabling Slack"
        );
        let interns: bool = sqlx::query_scalar("SELECT to_regclass('zuse_rust_slack_zappers') IS NOT NULL AND EXISTS(SELECT 1 FROM information_schema.columns WHERE table_schema=current_schema() AND table_name='zuse_rust_slack_threads' AND column_name='zapper_id')").fetch_one(&pool).await?;
        anyhow::ensure!(
            interns,
            "Apply 0105_slack_cloud_zappers.sql before enabling Slack"
        );
        let posts: bool =
            sqlx::query_scalar("SELECT to_regclass('zuse_rust_slack_zapper_posts') IS NOT NULL")
                .fetch_one(&pool)
                .await?;
        anyhow::ensure!(
            posts,
            "Apply 0106_slack_zapper_posts.sql before enabling Slack"
        );
        let scopes: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM information_schema.columns WHERE table_schema=current_schema() AND table_name='zuse_rust_slack_installs' AND column_name='granted_scopes')").fetch_one(&pool).await?;
        anyhow::ensure!(
            scopes,
            "Apply 0108_slack_granted_scopes.sql before enabling Slack"
        );
        let routes: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='zuse_rust_slack_zappers'::regclass AND conname='slack_zapper_routes_pkey')").fetch_one(&pool).await?;
        anyhow::ensure!(
            routes,
            "Apply 0109_slack_channel_zappers.sql before enabling Slack"
        );
        let wakes: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_trigger WHERE tgrelid='zuse_rust_slack_jobs'::regclass AND tgname='zuse_cloud_slack_jobs_wake')").fetch_one(&pool).await?;
        anyhow::ensure!(
            wakes,
            "Apply 0124_delivery_wakeups.sql before enabling Slack"
        );
        let operator = alerts::Operator::from_env()?.map(Arc::new);
        if operator.is_some() {
            let told: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM information_schema.columns WHERE table_schema=current_schema() AND table_name='zuse_rust_operator_alerts' AND column_name='told_at')").fetch_one(&pool).await?;
            anyhow::ensure!(
                told,
                "Apply 0126_tell_operator_alerts.sql before setting ZUSE_OPERATOR_ALERTS_SLACK"
            );
        }
        let master = MasterKey::parse(
            &std::env::var("CLOUD_DATA_ENCRYPTION_KEY")
                .or_else(|_| std::env::var("CLOUD_CREDENTIAL_VAULT_KEY"))?,
        )
        .map_err(|_| anyhow::anyhow!("Invalid Slack encryption key"))?;
        Ok(Self {
            app,
            locks: crate::db::session_lock::SessionLocks::shared(&pool),
            lock_key: Default::default(),
            swept: Default::default(),
            pool,
            master: Arc::new(master),
            config: Arc::new(config),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(15))
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
            #[cfg(not(feature = "local-acceptance"))]
            api_origin: "https://slack.com/api".into(),
            #[cfg(feature = "local-acceptance")]
            api_origin: crate::local_acceptance::fixture_url("/fixture-chat-app/api")?,
            retry_after: Arc::new(std::sync::atomic::AtomicI64::new(0)),
            operator,
        })
    }
    pub fn router(self) -> Router {
        Router::new()
            .route("/slack/events", post(http::events))
            .route("/slack/oauth/callback", get(http::callback))
            .route("/slack/oauth/start", get(http::start))
            .route("/slack/oauth/authorize", post(http::authorize))
            .route("/v1/cloud/slack", get(http::connections))
            .route("/v1/cloud/slack/connect", post(http::connect))
            .route("/v1/cloud/slack/disconnect", post(http::disconnect))
            .route("/v1/cloud/slack/confirm", post(http::confirm))
            .route("/v1/cloud/slack/update", post(http::update))
            .route("/v1/cloud/slack/channels", get(links::channels))
            // Apps from before the rename call `/zappers`.
            .route(
                "/v1/cloud/slack/zappers",
                get(interns::get).post(interns::change),
            )
            .route(
                "/v1/cloud/slack/interns",
                get(interns::get).post(interns::change),
            )
            .route(
                "/v1/cloud/slack/links",
                get(links::get_link).post(links::create),
            )
            .route("/v1/cloud/slack/links/update", post(links::update))
            .route("/v1/cloud/slack/links/remove", post(links::remove))
            .route("/v1/cloud/slack/links/post", post(links::post))
            .route("/v1/cloud/slack/channel", post(channel::for_desktop))
            .route(
                "/v1/cloud/workspaces/{id}/runtime/slack",
                post(channel::for_computer),
            )
            .route("/v1/cloud/slack/inbox", get(links::inbox))
            .route("/v1/cloud/slack/inbox/ack", post(links::ack))
            .route(
                "/slack/avatars/{mascot}/{file}",
                get(crate::intern_chat::avatars::avatar),
            )
            .route("/slack/pictures/{workspace}/{intern}/{file}", get(picture))
            .layer(DefaultBodyLimit::max(256 * 1024))
            .with_state(self)
    }
    /// One worker per process; a PostgreSQL advisory lock serializes all replicas.
    pub fn start_worker(
        &self,
        wakeups: Arc<crate::db::wake::Wakeups>,
    ) -> tokio::task::JoinHandle<()> {
        let service = self.clone();
        let mut sleeper = crate::db::wake::Sleeper::new(
            wakeups,
            crate::db::wake::Work::Slack,
            Duration::from_secs(2),
        );
        tokio::spawn(async move {
            loop {
                // Drain due work back to back; idle and errors wait. A processed
                // step has already pushed its own `next_at`, so this cannot spin.
                match service.work_once().await {
                    Ok(true) => continue,
                    Ok(false) => {}
                    Err(error) => tracing::warn!(code = error.code, "Slack delivery deferred"),
                }
                sleeper.sleep(service.next_due().await).await;
            }
        })
    }
    /// The member's Launch offers on the provider Slack tasks run on: the
    /// same offers a new cloud chat chooses from. `None` without a
    /// credential authority, where launches use the static catalog.
    async fn launch_offers(
        &self,
        access: &Access,
    ) -> Result<Option<zuse_protocol::cloud_launch::Offers>, ApiError> {
        let Some(authority) = self
            .app
            .runtime
            .as_ref()
            .and_then(|runtime| runtime.credential_authority())
        else {
            return Ok(None);
        };
        self.app
            .store
            .clone()
            .with_shared_connections(authority)
            .member_launch_offers(access, SLACK_PROVIDER)
            .await
            .map(Some)
    }
    /// The agents and models Slack settings offer: the member's connected
    /// agents and, with credits, Zuse's credit models.
    async fn launch_catalog(
        &self,
        access: &Access,
    ) -> Result<zuse_protocol::cloud_catalog::CloudAgentCatalog, ApiError> {
        Ok(match self.launch_offers(access).await? {
            Some(offers) => offers
                .picker_catalog()
                .unwrap_or(zuse_protocol::cloud_catalog::CloudAgentCatalog { providers: vec![] }),
            None => crate::model_catalog::launch_catalog(),
        })
    }
    /// Refuse Slack settings no new Slack thread could start with: a project
    /// that cannot launch, or an agent and model the member's offers lack.
    async fn check_settings(
        &self,
        access: &Access,
        project_id: &str,
        agent: &str,
        model: &str,
    ) -> Result<(), ApiError> {
        match self.launch_offers(access).await? {
            Some(offers) => {
                offers
                    .choose(&preference(agent, model))
                    .map_err(|refusal| ApiError::conflict(refusal.code()))?;
            }
            None => {
                if !crate::model_catalog::launch_catalog()
                    .providers
                    .iter()
                    .any(|p| String::from(p.id) == agent && p.resolve_model(model).is_some())
                {
                    return Err(ApiError::bad_request("slack_model_unavailable"));
                }
            }
        }
        if !self
            .app
            .store
            .launch_projects(&access.owner_id)
            .await?
            .iter()
            .any(|p| p["projectId"] == project_id && zuse_protocol::slack::project_ready(p))
        {
            return Err(ApiError::conflict("slack_project_not_ready"));
        }
        Ok(())
    }
    async fn access(&self, headers: &axum::http::HeaderMap) -> Result<Access, ApiError> {
        self.app.access(headers, AccessKind::Content).await
    }
    async fn member_access(&self, member: &Member) -> Result<Access, ApiError> {
        crate::access::for_member(
            &self.app,
            &member.account_id,
            &member.actor_id,
            member.organization_id.as_deref(),
            "slack_workspace_access_denied",
        )
        .await
    }
    fn seal<T: Serialize>(&self, context: &str, value: &T) -> Result<String, ApiError> {
        self.master
            .seal(
                context.as_bytes(),
                &serde_json::to_vec(value).map_err(|_| invalid())?,
            )
            .map_err(|_| unavailable())
    }
    fn open<T: for<'de> Deserialize<'de>>(
        &self,
        context: &str,
        value: &str,
    ) -> Result<T, ApiError> {
        let bytes = self
            .master
            .open(context.as_bytes(), value)
            .map_err(|_| unavailable())?;
        serde_json::from_slice(&bytes).map_err(|_| unavailable())
    }
    async fn api(&self, token: &str, method: &str, body: Value) -> Result<Value, ApiError> {
        self.call(token, method, body)
            .await?
            .map_err(|error| match error.as_str() {
                "message_not_found" | "cant_update_message" => {
                    ApiError::bad_request("slack_progress_reply_unavailable")
                }
                "missing_scope" | "not_in_channel" | "channel_not_found" => {
                    ApiError::forbidden("slack_channel_access_unavailable")
                }
                _ => unavailable(),
            })
    }
    /// One Web API call. The inner error is Slack's own error code, for callers
    /// that recover from specific failures (e.g. joining after `not_in_channel`).
    async fn call(
        &self,
        token: &str,
        method: &str,
        body: Value,
    ) -> Result<Result<Value, String>, ApiError> {
        let url = format!("{}/{method}", self.api_origin);
        // Slack's file upload methods take form fields, not JSON.
        let request = if method.starts_with("files.") {
            self.http.post(url).form(&body)
        } else if (method.starts_with("chat.") && method != "chat.getPermalink")
            || method.starts_with("reactions.")
            || method.starts_with("assistant.")
            || method == "conversations.join"
        {
            self.http.post(url).json(&body)
        } else {
            self.http.get(url).query(&body)
        };
        let response = request
            .bearer_auth(token)
            .send()
            .await
            .map_err(|_| unavailable())?;
        if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
            let seconds = response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<i64>().ok())
                .unwrap_or(60)
                .clamp(1, 3600);
            // Slack limits reading history far below everything else, and
            // reactions and loading status are decoration; neither may hold
            // back replies people wait for.
            if !matches!(method, "conversations.history" | "conversations.replies")
                && !method.starts_with("reactions.")
                && !method.starts_with("assistant.")
            {
                self.retry_after
                    .fetch_max(now() + seconds * 1000, std::sync::atomic::Ordering::Relaxed);
            }
            return Err(ApiError::unavailable("slack_rate_limited"));
        }
        if !response.status().is_success() {
            return Err(unavailable());
        }
        let bytes = crate::auth::bounded_body(response).await?;
        let value: Value = serde_json::from_slice(&bytes).map_err(|_| unavailable())?;
        if value["ok"] != true {
            return Ok(Err(value["error"].as_str().unwrap_or("").to_owned()));
        }
        Ok(Ok(value))
    }
}
#[derive(Serialize, Deserialize)]
struct Member {
    account_id: String,
    actor_id: String,
    organization_id: Option<String>,
    settings: ConnectRequest,
    revision: String,
}
/// Slack tasks run on this cloud provider.
const SLACK_PROVIDER: &str = "boxd";
/// A member's saved Slack agent and model as a Launch preference. Older
/// links saved Claude Code as `claude`; an empty model is the agent's
/// default.
pub(crate) fn preference(agent: &str, model: &str) -> zuse_protocol::cloud_launch::Preference {
    let agent = if agent == "claude" {
        "claude-code"
    } else {
        agent
    };
    let model = Some(model).filter(|m| !m.is_empty());
    let payer = model
        .filter(|m| zuse_protocol::cloud_launch::is_credit_model(m))
        .map(|_| zuse_protocol::cloud_launch::Payer::Credits);
    match zuse_protocol::HarnessId::try_from(agent.to_owned()) {
        Ok(harness) => zuse_protocol::cloud_launch::Preference::from_pick(
            harness,
            model,
            None,
            Default::default(),
            payer,
        ),
        Err(_) => zuse_protocol::cloud_launch::Preference {
            model: model.map(str::to_owned),
            payer,
            ..Default::default()
        },
    }
}
#[derive(Clone, Serialize, Deserialize)]
struct Event {
    #[serde(default)]
    result_message: Option<String>,
    /// The task command tracking `result_message` when it isn't
    /// `<message>` without its `-message` suffix (a chat's launch).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    result_command: Option<String>,
    // Queued jobs keep the pre-rename names, which older servers read.
    #[serde(default, rename = "zapper", alias = "intern")]
    intern: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        rename = "zapper_routes",
        alias = "intern_routes"
    )]
    intern_routes: Vec<interns::Route>,
    #[serde(default)]
    persona: Option<zuse_protocol::slack::Persona>,
    team: String,
    id: String,
    channel: String,
    user: String,
    ts: String,
    thread: String,
    text: String,
    /// Files attached to the request and to the messages it reads.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    files: Vec<attachments::Incoming>,
    #[serde(default)]
    too_large: bool,
    #[serde(default)]
    generation: String,
    #[serde(default)]
    revision: String,
    /// The sender has no linked Zuse member and Slack confirmed they are a
    /// person in the installed workspace (not a bot, guest or someone from
    /// another team). Checked once, then carried to every later pass.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    workspace_member: bool,
    #[serde(default)]
    source: Option<zuse_protocol::slack::MessageSource>,
    #[serde(default)]
    workspace: Option<String>,
    #[serde(default)]
    session: Option<String>,
    #[serde(default)]
    progress_ts: Option<String>,
    #[serde(default)]
    replacement_for: Option<String>,
    #[serde(default)]
    result: Option<String>,
    #[serde(default)]
    submitted_at: Option<i64>,
    #[serde(default)]
    context: Vec<String>,
    #[serde(default)]
    context_cursor: Option<String>,
    /// Earlier thread messages left out of `context` to keep it within its
    /// size limit; the request says how many.
    #[serde(default, skip_serializing_if = "is_zero")]
    context_omitted: usize,
    /// Slack shows this request as received with a reaction and a loading
    /// status, so no interim progress messages are posted in the thread.
    #[serde(default)]
    acknowledged: bool,
    /// When the thread's loading status was last set; Slack clears it on its
    /// own after a while.
    #[serde(default)]
    status_at: Option<i64>,
    /// The agent finished the turn without an error.
    #[serde(default)]
    succeeded: bool,
    /// The agent's question already posted in the thread, by input request.
    #[serde(default)]
    asked: Option<String>,
    /// The install granted `chat:write.customize`, so posts and the loading
    /// status may carry an Intern's name and icon. Read from the install on
    /// every pass, never stored.
    #[serde(skip)]
    customize: bool,
}
fn is_zero(value: &usize) -> bool {
    *value == 0
}
fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
fn hash(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}
fn nonce() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}
fn invalid() -> ApiError {
    ApiError::bad_request("invalid_slack_request")
}
fn unavailable() -> ApiError {
    ApiError::unavailable("slack_unavailable")
}
fn job_context(team: &str, id: &str) -> String {
    format!("zuse-slack-job-v1\n{team}\n{id}")
}

async fn picture(
    axum::extract::State(slack): axum::extract::State<Slack>,
    axum::extract::Path((workspace, intern, file)): axum::extract::Path<(String, String, String)>,
) -> axum::response::Response {
    crate::intern_chat::avatars::picture(&slack.app, &workspace, &intern, &file).await
}
