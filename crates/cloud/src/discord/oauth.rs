//! Connecting Discord in a browser: add the shared bot to a server, and prove
//! which Discord user a Zuse member is.
use super::{shared::Config, *};
use axum::{
    Form,
    extract::{Query, State},
    http::{HeaderMap, HeaderValue, header},
    response::{Html, IntoResponse, Redirect, Response},
};
use sqlx::Row;

/// What a person's own bot needs, plus managing the roles and webhooks that
/// stand for Interns.
const PERMISSIONS: u64 = http::PERMISSIONS | (1 << 28) | (1 << 29);
const STATE_TTL_MS: i64 = 10 * 60 * 1000;
const PENDING_TTL_MS: i64 = 30 * 60 * 1000;

#[derive(Serialize, Deserialize)]
struct Started {
    account: String,
    actor: String,
    /// Choose a server too, not only prove who the person is.
    install: bool,
    /// Originating Intern when `install` is true, so confirmation enables that Intern.
    #[serde(default)]
    workspace_id: Option<String>,
    /// Stored under its pre-rename name, which older servers read.
    #[serde(default, rename = "zapper_id", alias = "intern_id")]
    intern_id: Option<String>,
}
#[derive(Deserialize)]
pub(super) struct StateQuery {
    state: String,
    code: Option<String>,
}

pub(super) fn administers(access: &Access) -> bool {
    access.membership.is_none() || access.require_workspace_administration().is_ok()
}
fn nonce() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}
fn context(state: &str) -> String {
    format!("zuse-discord-oauth-v1\n{}", hash(state))
}
fn expired() -> ApiError {
    ApiError::unauthorized("discord_oauth_expired")
}
fn browser(headers: &HeaderMap) -> Result<&str, ApiError> {
    headers
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.split(';')
                .find_map(|v| v.trim().strip_prefix("zuse_discord="))
        })
        .filter(|v| !v.is_empty())
        .ok_or_else(|| ApiError::unauthorized("discord_oauth_browser_mismatch"))
}
fn page(card: &zuse_browser_page::Card<'_>, cookie: &str) -> Result<Response, ApiError> {
    let mut response = Html(zuse_browser_page::card(card)).into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::SET_COOKIE,
        HeaderValue::from_str(&format!(
            "zuse_discord={cookie}; Path=/discord/oauth; HttpOnly; Secure; SameSite=Lax; Max-Age=600"
        ))
        .map_err(|_| invalid())?,
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    // no-referrer makes browsers send `Origin: null` on the page's own form
    // POST, which `authorize`'s origin check refuses (Slack hit the same in
    // #1008). strict-origin still keeps the OAuth state out of referrers.
    headers.insert("referrer-policy", HeaderValue::from_static("strict-origin"));
    // The form's POST redirects to Discord's authorize page; form-action
    // covers that redirect too.
    headers.insert(
        "content-security-policy",
        HeaderValue::from_str(&zuse_browser_page::content_security_policy_redirecting_to(
            "https://discord.com",
        ))
        .map_err(|_| invalid())?,
    );
    Ok(response)
}

impl Discord {
    fn config(&self) -> Result<&Config, ApiError> {
        self.shared
            .as_deref()
            .ok_or_else(|| ApiError::not_found("discord_shared_bot_disabled"))
    }
    /// A single-use address to continue at in a browser.
    pub(super) async fn begin(
        &self,
        access: &Access,
        target: Option<&http::Target>,
        install: bool,
    ) -> Result<String, ApiError> {
        let config = self.config()?;
        if install && !administers(access) {
            return Err(ApiError::forbidden("workspace_admin_required"));
        }
        let state = nonce();
        let payload = self.seal(
            &context(&state),
            &Started {
                account: access.owner_id.clone(),
                actor: access.actor.account_id.clone(),
                install,
                workspace_id: if install {
                    target.map(|t| t.workspace_id.clone())
                } else {
                    None
                },
                intern_id: if install {
                    target.map(|t| t.intern_id.clone())
                } else {
                    None
                },
            },
        )?;
        sqlx::query(
            "INSERT INTO zuse_rust_discord_oauth(state_hash,payload,expires_at) VALUES($1,$2,$3)",
        )
        .bind(hash(&state))
        .bind(payload)
        .bind(now() + STATE_TTL_MS)
        .execute(&self.pool)
        .await?;
        Ok(format!(
            "{}/discord/oauth/start?state={state}",
            config.public_base()
        ))
    }
    /// Trade the code for who signed in and, when installing, which server
    /// they added the bot to. Discord names the server in its own reply, so
    /// nothing from the browser's address is trusted.
    async fn exchange(&self, config: &Config, code: &str) -> Result<(Value, Value), ApiError> {
        let response = self
            .http
            .post(format!("{}/oauth2/token", self.api_origin))
            .form(&[
                ("client_id", config.client_id.as_str()),
                ("client_secret", config.client_secret.as_str()),
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", config.redirect_uri.as_str()),
            ])
            .send()
            .await
            .map_err(|_| unavailable())?;
        if !response.status().is_success() {
            return Err(unavailable());
        }
        let granted: Value = serde_json::from_slice(&crate::auth::bounded_body(response).await?)
            .map_err(|_| unavailable())?;
        let token = granted["access_token"].as_str().ok_or_else(unavailable)?;
        let response = self
            .http
            .get(format!("{}/users/@me", self.api_origin))
            .bearer_auth(token)
            .send()
            .await
            .map_err(|_| unavailable())?;
        if !response.status().is_success() {
            return Err(unavailable());
        }
        let user: Value = serde_json::from_slice(&crate::auth::bounded_body(response).await?)
            .map_err(|_| unavailable())?;
        Ok((user, granted["guild"].clone()))
    }
    /// Accept or decline a finished sign-in. Returns the added server and the
    /// originating Intern target (if any).
    pub(super) async fn confirm(
        &self,
        access: &Access,
        pending: &str,
        accept: bool,
    ) -> Result<Option<(String, Option<http::Target>)>, ApiError> {
        let mut tx = self.pool.begin().await?;
        let row = sqlx::query("DELETE FROM zuse_rust_discord_pending WHERE pending_id=$1 AND account_id=$2 AND actor_id=$3 AND expires_at>$4 RETURNING user_id,user_name,guild_id,guild_name,workspace_id,zapper_id")
            .bind(pending).bind(&access.owner_id).bind(&access.actor.account_id).bind(now()).fetch_optional(&mut *tx).await?
            .ok_or_else(|| ApiError::not_found("discord_confirmation_expired"))?;
        if !accept {
            tx.commit().await?;
            return Ok(None);
        }
        let guild: Option<String> = row.get("guild_id");
        let origin = row
            .get::<Option<String>, _>("workspace_id")
            .zip(row.get::<Option<String>, _>("zapper_id"))
            .map(|(workspace_id, intern_id)| http::Target {
                workspace_id,
                intern_id,
            });
        if let Some(guild) = &guild {
            if !administers(access) {
                return Err(ApiError::forbidden("workspace_admin_required"));
            }
            let bot = self.shared_bot().await?.ok_or_else(unavailable)?;
            // A server another account connected stays with it.
            let saved = sqlx::query("INSERT INTO zuse_rust_discord_servers(guild_id,bot_id,account_id,guild_name) VALUES($1,$2,$3,$4) ON CONFLICT(guild_id) DO UPDATE SET bot_id=$2,guild_name=$4 WHERE zuse_rust_discord_servers.account_id=$3")
                .bind(guild).bind(bot).bind(&access.owner_id).bind(row.get::<Option<String>, _>("guild_name").unwrap_or_default())
                .execute(&mut *tx).await?.rows_affected();
            if saved == 0 {
                return Err(ApiError::conflict("discord_server_connected_elsewhere"));
            }
        }
        let user: String = row.get("user_id");
        sqlx::query("DELETE FROM zuse_rust_discord_members WHERE account_id=$1 AND (user_id=$2 OR actor_id=$3)")
            .bind(&access.owner_id).bind(&user).bind(&access.actor.account_id).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO zuse_rust_discord_members(account_id,user_id,actor_id,user_name) VALUES($1,$2,$3,$4)")
            .bind(&access.owner_id).bind(&user).bind(&access.actor.account_id).bind(row.get::<String, _>("user_name")).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(guild.map(|guild| (guild, origin)))
    }
}

pub(super) async fn start(
    State(s): State<Discord>,
    Query(q): Query<StateQuery>,
) -> Result<Response, ApiError> {
    s.config()?;
    let browser = nonce();
    let payload: Option<String> = sqlx::query_scalar("UPDATE zuse_rust_discord_oauth SET browser_hash=$2 WHERE state_hash=$1 AND browser_hash='' AND expires_at>$3 RETURNING payload")
        .bind(hash(&q.state)).bind(hash(&browser)).bind(now()).fetch_optional(&s.pool).await?;
    let started: Started = s.open(&context(&q.state), &payload.ok_or_else(expired)?)?;
    let workspace = started
        .account
        .strip_prefix("organization:")
        .unwrap_or("Personal");
    page(
        &zuse_browser_page::Card {
            facts: vec![
                ("Zuse account", started.actor.clone()),
                ("Workspace", workspace.to_owned()),
            ],
            actions: vec![zuse_browser_page::Action::Form {
                label: if started.install {
                    "Choose Discord server"
                } else {
                    "Continue to Discord"
                },
                action: "/discord/oauth/authorize",
                fields: vec![("state", q.state.clone())],
                pending: "Opening Discord…",
            }],
            hint: Some("Close this page to cancel."),
            ..zuse_browser_page::Card::notice(
                "Discord",
                "Connect",
                zuse_browser_page::Tone::Waiting,
                "Connect Discord to Zuse",
                "Requests from your Discord account will use this Zuse account's Interns and cloud usage.",
            )
        },
        &browser,
    )
}
pub(super) async fn authorize(
    State(s): State<Discord>,
    headers: HeaderMap,
    Form(q): Form<StateQuery>,
) -> Result<Response, ApiError> {
    let config = s.config()?;
    if headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) != Some(config.public_base()) {
        return Err(ApiError::forbidden("discord_oauth_origin_mismatch"));
    }
    let payload: Option<String> = sqlx::query_scalar("UPDATE zuse_rust_discord_oauth SET authorized=true WHERE state_hash=$1 AND browser_hash=$2 AND authorized=false AND expires_at>$3 RETURNING payload")
        .bind(hash(&q.state)).bind(hash(browser(&headers)?)).bind(now()).fetch_optional(&s.pool).await?;
    let started: Started = s.open(&context(&q.state), &payload.ok_or_else(expired)?)?;
    let mut url =
        reqwest::Url::parse("https://discord.com/oauth2/authorize").map_err(|_| invalid())?;
    {
        let mut query = url.query_pairs_mut();
        query
            .append_pair("client_id", &config.client_id)
            .append_pair("response_type", "code")
            .append_pair("redirect_uri", &config.redirect_uri)
            .append_pair("state", &q.state);
        if started.install {
            query
                .append_pair("scope", "bot identify")
                .append_pair("permissions", &PERMISSIONS.to_string());
        } else {
            query.append_pair("scope", "identify");
        }
    }
    Ok(Redirect::to(url.as_str()).into_response())
}
pub(super) async fn callback(
    State(s): State<Discord>,
    headers: HeaderMap,
    Query(q): Query<StateQuery>,
) -> Result<Response, ApiError> {
    let config = s.config()?;
    let payload: Option<String> = sqlx::query_scalar("DELETE FROM zuse_rust_discord_oauth WHERE state_hash=$1 AND browser_hash=$2 AND authorized=true AND expires_at>$3 RETURNING payload")
        .bind(hash(&q.state)).bind(hash(browser(&headers)?)).bind(now()).fetch_optional(&s.pool).await?;
    let started: Started = s.open(&context(&q.state), &payload.ok_or_else(expired)?)?;
    let code = q
        .code
        .ok_or_else(|| ApiError::bad_request("discord_oauth_cancelled"))?;
    let (user, guild) = s.exchange(config, &code).await?;
    let user_id = user["id"].as_str().ok_or_else(unavailable)?;
    let guild_id = guild["id"].as_str().filter(|_| started.install);
    if started.install && guild_id.is_none() {
        return Err(unavailable());
    }
    // Finishing Discord's page does not prove who asked for it: a leaked start
    // address could be completed by someone else. The Zuse account that
    // started this confirms the Discord user and server from inside Zuse.
    sqlx::query("INSERT INTO zuse_rust_discord_pending(pending_id,account_id,actor_id,user_id,user_name,guild_id,guild_name,workspace_id,zapper_id,expires_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)")
        .bind(nonce()).bind(&started.account).bind(&started.actor).bind(user_id).bind(gateway::display_name(&user))
        .bind(guild_id).bind(guild_id.map(|_| shared::role_name(guild["name"].as_str().unwrap_or("Discord server"))))
        .bind(started.workspace_id.as_deref()).bind(started.intern_id.as_deref())
        .bind(now() + PENDING_TTL_MS).execute(&s.pool).await?;
    page(
        &zuse_browser_page::Card {
            hint: Some("Nothing runs from Discord until you confirm. You can close this tab."),
            ..zuse_browser_page::Card::notice(
                "Discord",
                "Confirm in Zuse",
                zuse_browser_page::Tone::Waiting,
                "One more step",
                "Return to Zuse, open the Intern's menu → Discord and confirm there.",
            )
        },
        "",
    )
}
