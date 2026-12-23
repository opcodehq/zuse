//! The Intern menu's Discord settings: tag it through the shared bot or
//! give it a bot of its own, and link an account.
use super::*;
use axum::{
    Json,
    extract::{Query, State},
    http::HeaderMap,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use sqlx::Row;

/// `GATEWAY_MESSAGE_CONTENT` and its variant for bots in under 100 servers.
const MESSAGE_CONTENT_FLAGS: i64 = (1 << 18) | (1 << 19);
const MESSAGE_CONTENT_LIMITED: i64 = 1 << 19;
/// Add reactions (the 👀/✅/⚠️ status marks), view channels, send messages,
/// read history, open public threads and write in threads.
pub(super) const PERMISSIONS: u64 =
    (1 << 6) | (1 << 10) | (1 << 11) | (1 << 16) | (1 << 35) | (1 << 38);
pub(super) const CODE_PREFIX: &str = "ZUSE-";
const CODE_TTL_MS: i64 = 10 * 60 * 1000;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Target {
    pub(super) workspace_id: String,
    #[serde(alias = "zapperId")]
    pub(super) intern_id: String,
}
#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(super) enum Change {
    /// Start connecting through the shared bot: the caller's Discord account
    /// and, with `install`, a server.
    Begin {
        install: bool,
    },
    Confirm {
        pending_id: String,
        accept: bool,
    },
    /// Let people tag this Intern in a connected server, or stop.
    Place {
        guild_id: String,
        on: bool,
    },
    /// Give this Intern the bot behind `token`, or replace its token.
    Connect {
        token: String,
    },
    Disconnect,
    /// Issue a code that proves which Discord user the caller is.
    Pair,
    Unpair,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Request {
    workspace_id: String,
    #[serde(alias = "zapperId")]
    intern_id: String,
    #[serde(flatten)]
    change: Change,
}

impl Discord {
    async fn view(&self, access: &Access, target: &Target) -> Result<Value, ApiError> {
        let bot = sqlx::query("SELECT bot_id,application_id,bot_name,status,content_intent FROM zuse_rust_discord_bots WHERE workspace_id=$1 AND zapper_id=$2 AND account_id=$3")
            .bind(&target.workspace_id).bind(&target.intern_id).bind(&access.owner_id).fetch_optional(&self.pool).await?
            .map(|row| {
                let application: String = row.get("application_id");
                json!({
                    "id": row.get::<String, _>("bot_id"),
                    "name": row.get::<String, _>("bot_name"),
                    "status": row.get::<String, _>("status"),
                    "readsThreads": row.get::<bool, _>("content_intent"),
                    "inviteUrl": format!("https://discord.com/oauth2/authorize?client_id={application}&scope=bot&permissions={PERMISSIONS}"),
                })
            });
        let member: Option<String> = sqlx::query_scalar(
            "SELECT user_name FROM zuse_rust_discord_members WHERE account_id=$1 AND actor_id=$2",
        )
        .bind(&access.owner_id)
        .bind(&access.actor.account_id)
        .fetch_optional(&self.pool)
        .await?;
        let mut view = json!({"bot": bot, "member": member, "shared": null});
        if let Some(shared) = self.shared_bot().await? {
            let servers = sqlx::query("SELECT s.guild_id,s.guild_name,z.role_name FROM zuse_rust_discord_servers s LEFT JOIN zuse_rust_discord_zappers z ON z.guild_id=s.guild_id AND z.workspace_id=$3 AND z.zapper_id=$4 WHERE s.account_id=$1 AND s.bot_id=$2 ORDER BY lower(s.guild_name),s.guild_id")
                .bind(&access.owner_id).bind(&shared).bind(&target.workspace_id).bind(&target.intern_id).fetch_all(&self.pool).await?;
            let pending = sqlx::query("SELECT pending_id,user_name,guild_name FROM zuse_rust_discord_pending WHERE account_id=$1 AND actor_id=$2 AND expires_at>$3 AND (zapper_id IS NULL OR (workspace_id=$4 AND zapper_id=$5)) ORDER BY expires_at DESC LIMIT 1")
                .bind(&access.owner_id).bind(&access.actor.account_id).bind(now()).bind(&target.workspace_id).bind(&target.intern_id).fetch_optional(&self.pool).await?;
            view["shared"] = json!({
                "servers": servers.iter().map(|row| json!({
                    "id": row.get::<String, _>("guild_id"),
                    "name": row.get::<String, _>("guild_name"),
                    "tag": row.get::<Option<String>, _>("role_name"),
                })).collect::<Vec<_>>(),
                "pending": pending.map(|row| json!({
                    "id": row.get::<String, _>("pending_id"),
                    "user": row.get::<String, _>("user_name"),
                    "server": row.get::<Option<String>, _>("guild_name"),
                })),
            });
        }
        Ok(view)
    }
    /// Turn on reading messages that do not mention the bot, which otherwise
    /// takes a trip to the developer portal. Returns the application id and
    /// whether the bot may; one that may not still works by mention.
    pub(super) async fn allow_message_content(
        &self,
        token: &str,
    ) -> Result<(Option<String>, bool), ApiError> {
        let application = self
            .api(token, Method::GET, "/applications/@me", None)
            .await?;
        let flags = application["flags"].as_i64().unwrap_or(0);
        let content = flags & MESSAGE_CONTENT_FLAGS != 0
            || self
                .api(
                    token,
                    Method::PATCH,
                    "/applications/@me",
                    Some(json!({"flags": flags | MESSAGE_CONTENT_LIMITED})),
                )
                .await
                .is_ok_and(|app| app["flags"].as_i64().unwrap_or(0) & MESSAGE_CONTENT_FLAGS != 0);
        Ok((application["id"].as_str().map(str::to_owned), content))
    }
    /// Holding the token is the proof of owning the bot.
    async fn connect_bot(
        &self,
        access: &Access,
        target: &Target,
        token: &str,
    ) -> Result<(), ApiError> {
        let token = token.trim();
        let token = token.strip_prefix("Bot ").unwrap_or(token).trim();
        if token.is_empty() || token.len() > 200 || !token.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(ApiError::bad_request("discord_token_invalid"));
        }
        let intern = self
            .cloud_intern(access, &target.workspace_id, &target.intern_id)
            .await?;
        let user = self.api(token, Method::GET, "/users/@me", None).await?;
        let (application, content) = self.allow_message_content(token).await?;
        let (Some(bot), Some(name), Some(application_id)) =
            (user["id"].as_str(), user["username"].as_str(), application)
        else {
            return Err(unavailable());
        };
        if user["bot"] != true {
            return Err(ApiError::bad_request("discord_token_invalid"));
        }
        let mut tx = self.pool.begin().await?;
        // A different bot replaces the one this Intern had.
        sqlx::query("DELETE FROM zuse_rust_discord_bots WHERE workspace_id=$1 AND zapper_id=$2 AND account_id=$3 AND bot_id<>$4")
            .bind(&target.workspace_id).bind(&target.intern_id).bind(&access.owner_id).bind(bot).execute(&mut *tx).await?;
        let saved = sqlx::query("INSERT INTO zuse_rust_discord_bots(bot_id,application_id,bot_name,account_id,workspace_id,zapper_id,credentials,generation,content_intent) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9) ON CONFLICT(bot_id) DO UPDATE SET application_id=$2,bot_name=$3,credentials=$7,generation=$8,content_intent=$9,status='connecting',resume=NULL WHERE zuse_rust_discord_bots.account_id=$4 AND zuse_rust_discord_bots.workspace_id=$5 AND zuse_rust_discord_bots.zapper_id=$6")
            .bind(bot).bind(application_id).bind(name).bind(&access.owner_id).bind(&target.workspace_id).bind(&target.intern_id)
            .bind(self.seal(&bot_context(bot), &token)?).bind(uuid::Uuid::new_v4().to_string()).bind(content)
            .execute(&mut *tx).await?.rows_affected();
        if saved == 0 {
            return Err(ApiError::conflict("discord_bot_already_connected"));
        }
        tx.commit().await?;
        // A bot without a picture takes the Intern's. Cosmetic, so a refusal
        // does not fail the connection.
        if user["avatar"].is_null() {
            let picture = match intern.config.avatar_image.clone() {
                Some(image) => Ok(image),
                None => {
                    let avatar = intern.config.avatar.clone().unwrap_or_else(|| {
                        zuse_protocol::presentation::intern_mascots::default_avatar(&intern.id)
                    });
                    crate::intern_chat::avatars::render_avatar(&avatar)
                        .map(|png| format!("data:image/png;base64,{}", STANDARD.encode(png)))
                }
            };
            if let Ok(avatar) = picture {
                let _ = self
                    .api(
                        token,
                        Method::PATCH,
                        "/users/@me",
                        Some(json!({"avatar": avatar})),
                    )
                    .await;
            }
        }
        Ok(())
    }
    async fn pair(&self, access: &Access, target: &Target) -> Result<Value, ApiError> {
        let bot: String = sqlx::query_scalar("SELECT bot_id FROM zuse_rust_discord_bots WHERE workspace_id=$1 AND zapper_id=$2 AND account_id=$3")
            .bind(&target.workspace_id).bind(&target.intern_id).bind(&access.owner_id).fetch_optional(&self.pool).await?
            .ok_or_else(|| ApiError::conflict("discord_bot_not_connected"))?;
        let code = format!(
            "{CODE_PREFIX}{}",
            &uuid::Uuid::new_v4().simple().to_string().to_uppercase()[..12]
        );
        let expires = now() + CODE_TTL_MS;
        let mut tx = self.pool.begin().await?;
        // Only the newest code works.
        sqlx::query("DELETE FROM zuse_rust_discord_pairings WHERE bot_id=$1 AND account_id=$2 AND actor_id=$3")
            .bind(&bot).bind(&access.owner_id).bind(&access.actor.account_id).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO zuse_rust_discord_pairings(code_hash,bot_id,account_id,actor_id,expires_at) VALUES($1,$2,$3,$4,$5)")
            .bind(hash(&code)).bind(&bot).bind(&access.owner_id).bind(&access.actor.account_id).bind(expires).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(json!({"code": code, "expiresAt": expires}))
    }
    /// Changing an Intern's bot or server placement requires Intern management
    /// permission (owner or workspace admin), not merely visibility.
    async fn require_intern_manager(
        &self,
        access: &Access,
        workspace: &str,
    ) -> Result<(), ApiError> {
        let row: Value = sqlx::query_scalar(
            "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id=$1 AND account_id=$2",
        )
        .bind(workspace)
        .bind(&access.owner_id)
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(|| ApiError::not_found("cloud_workspace_not_found"))?;
        crate::access::WorkspaceChat::from_row(&row)?
            .authorize(access, crate::access::ChatOperation::ManageIntern)
            .map_err(|_| ApiError::forbidden("zapper_owner_required"))
    }
}

pub(super) async fn get(
    State(s): State<Discord>,
    headers: HeaderMap,
    Query(target): Query<Target>,
) -> Result<Json<Value>, ApiError> {
    let access = s.access(&headers).await?;
    s.cloud_intern(&access, &target.workspace_id, &target.intern_id)
        .await?;
    Ok(Json(s.view(&access, &target).await?))
}
pub(super) async fn change(
    State(s): State<Discord>,
    headers: HeaderMap,
    Json(request): Json<Request>,
) -> Result<Json<Value>, ApiError> {
    let access = s.access(&headers).await?;
    let target = Target {
        workspace_id: request.workspace_id,
        intern_id: request.intern_id,
    };
    let intern = s
        .cloud_intern(&access, &target.workspace_id, &target.intern_id)
        .await?;
    let mut pairing = Value::Null;
    let mut url = None;
    match request.change {
        Change::Begin { install } => {
            if install {
                s.require_intern_manager(&access, &target.workspace_id)
                    .await?;
            }
            url = Some(s.begin(&access, Some(&target), install).await?);
        }
        Change::Confirm { pending_id, accept } => {
            // Place the Intern that started the installation, only if the
            // caller may manage that Intern.
            if let Some((guild, origin)) = s.confirm(&access, &pending_id, accept).await? {
                let place_target = origin.as_ref().unwrap_or(&target);
                let place_intern = if place_target.workspace_id == target.workspace_id
                    && place_target.intern_id == target.intern_id
                {
                    Ok(intern.clone())
                } else {
                    s.cloud_intern(&access, &place_target.workspace_id, &place_target.intern_id)
                        .await
                };
                if s.require_intern_manager(&access, &place_target.workspace_id)
                    .await
                    .is_ok()
                    && let Ok(place_intern) = place_intern
                {
                    match s
                        .add_to_server(
                            &access.owner_id,
                            &place_target.workspace_id,
                            &guild,
                            &place_intern,
                        )
                        .await
                    {
                        Ok(true) => {
                            let server_name: String = sqlx::query_scalar(
                                "SELECT guild_name FROM zuse_rust_discord_servers WHERE guild_id=$1",
                            )
                            .bind(&guild)
                            .fetch_optional(&s.pool)
                            .await
                            .ok()
                            .flatten()
                            .unwrap_or_else(|| guild.clone());
                            crate::intern_chat::wake_channel_joined(
                                &s.app,
                                &access,
                                &place_target.workspace_id,
                                &place_intern,
                                "Discord",
                                &server_name,
                                &guild,
                                now(),
                            )
                            .await;
                        }
                        Ok(false) => {}
                        Err(error) => {
                            tracing::warn!(
                                code = error.code,
                                "Intern not added to its new Discord server"
                            );
                        }
                    }
                }
            }
        }
        Change::Place { guild_id, on: true } => {
            s.require_intern_manager(&access, &target.workspace_id)
                .await?;
            let created = s
                .add_to_server(&access.owner_id, &target.workspace_id, &guild_id, &intern)
                .await?;
            if created {
                let server_name: String = sqlx::query_scalar(
                    "SELECT guild_name FROM zuse_rust_discord_servers WHERE guild_id=$1",
                )
                .bind(&guild_id)
                .fetch_optional(&s.pool)
                .await
                .ok()
                .flatten()
                .unwrap_or_else(|| guild_id.clone());
                crate::intern_chat::wake_channel_joined(
                    &s.app,
                    &access,
                    &target.workspace_id,
                    &intern,
                    "Discord",
                    &server_name,
                    &guild_id,
                    now(),
                )
                .await;
            }
        }
        Change::Place {
            guild_id,
            on: false,
        } => {
            s.require_intern_manager(&access, &target.workspace_id)
                .await?;
            s.remove_from_server(
                &access.owner_id,
                &target.workspace_id,
                &guild_id,
                &target.intern_id,
            )
            .await?;
        }
        Change::Connect { token } => {
            s.require_intern_manager(&access, &target.workspace_id)
                .await?;
            s.connect_bot(&access, &target, &token).await?;
        }
        Change::Disconnect => {
            s.require_intern_manager(&access, &target.workspace_id)
                .await?;
            sqlx::query("DELETE FROM zuse_rust_discord_bots WHERE workspace_id=$1 AND zapper_id=$2 AND account_id=$3")
                .bind(&target.workspace_id).bind(&target.intern_id).bind(&access.owner_id).execute(&s.pool).await?;
        }
        Change::Pair => pairing = s.pair(&access, &target).await?,
        Change::Unpair => {
            sqlx::query(
                "DELETE FROM zuse_rust_discord_members WHERE account_id=$1 AND actor_id=$2",
            )
            .bind(&access.owner_id)
            .bind(&access.actor.account_id)
            .execute(&s.pool)
            .await?;
        }
    }
    let mut view = s.view(&access, &target).await?;
    view["pairing"] = pairing;
    view["url"] = json!(url);
    Ok(Json(view))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AccountConnectRequest {
    #[serde(default = "default_true")]
    install: bool,
}
fn default_true() -> bool {
    true
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AccountConfirmRequest {
    pending_id: String,
    accept: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct AccountDisconnectRequest {
    guild_id: String,
}

impl Discord {
    async fn account_view(&self, access: &Access) -> Result<Value, ApiError> {
        let member: Option<String> = sqlx::query_scalar(
            "SELECT user_name FROM zuse_rust_discord_members WHERE account_id=$1 AND actor_id=$2",
        )
        .bind(&access.owner_id)
        .bind(&access.actor.account_id)
        .fetch_optional(&self.pool)
        .await?;
        let Some(shared) = self.shared_bot().await? else {
            return Ok(json!({
                "available": false,
                "canInstall": oauth::administers(access),
                "member": member,
                "servers": [],
                "pending": [],
            }));
        };
        let servers = sqlx::query(
            "SELECT guild_id, guild_name FROM zuse_rust_discord_servers WHERE account_id=$1 AND bot_id=$2 ORDER BY lower(guild_name), guild_id",
        )
        .bind(&access.owner_id)
        .bind(&shared)
        .fetch_all(&self.pool)
        .await?;
        let pending = sqlx::query(
            "SELECT pending_id, user_name, guild_name FROM zuse_rust_discord_pending WHERE account_id=$1 AND actor_id=$2 AND expires_at>$3 ORDER BY expires_at DESC",
        )
        .bind(&access.owner_id)
        .bind(&access.actor.account_id)
        .bind(now())
        .fetch_all(&self.pool)
        .await?;
        Ok(json!({
            "available": true,
            "canInstall": oauth::administers(access),
            "member": member,
            "servers": servers.iter().map(|row| json!({
                "guildId": row.get::<String, _>("guild_id"),
                "guildName": row.get::<String, _>("guild_name"),
            })).collect::<Vec<_>>(),
            "pending": pending.iter().map(|row| json!({
                "pendingId": row.get::<String, _>("pending_id"),
                "userName": row.get::<String, _>("user_name"),
                "guildName": row.get::<Option<String>, _>("guild_name"),
            })).collect::<Vec<_>>(),
        }))
    }
}

pub(super) async fn account_get(
    State(s): State<Discord>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let access = s.access(&headers).await?;
    Ok(Json(s.account_view(&access).await?))
}

pub(super) async fn account_connect(
    State(s): State<Discord>,
    headers: HeaderMap,
    Json(request): Json<AccountConnectRequest>,
) -> Result<Json<Value>, ApiError> {
    let access = s.access(&headers).await?;
    let url = s.begin(&access, None, request.install).await?;
    Ok(Json(json!({ "url": url })))
}

pub(super) async fn account_confirm(
    State(s): State<Discord>,
    headers: HeaderMap,
    Json(request): Json<AccountConfirmRequest>,
) -> Result<Json<Value>, ApiError> {
    let access = s.access(&headers).await?;
    s.confirm(&access, &request.pending_id, request.accept)
        .await?;
    if request.accept {
        let event = crate::audit::Event::new("connection.discord.connect");
        crate::audit::record(&s.app, &access, event).await;
    }
    Ok(Json(s.account_view(&access).await?))
}

pub(super) async fn account_disconnect(
    State(s): State<Discord>,
    headers: HeaderMap,
    Json(request): Json<AccountDisconnectRequest>,
) -> Result<Json<Value>, ApiError> {
    let access = s.access(&headers).await?;
    if !oauth::administers(&access) {
        return Err(ApiError::forbidden("workspace_admin_required"));
    }
    sqlx::query("DELETE FROM zuse_rust_discord_servers WHERE account_id=$1 AND guild_id=$2")
        .bind(&access.owner_id)
        .bind(&request.guild_id)
        .execute(&s.pool)
        .await?;
    let event = crate::audit::Event::new("connection.discord.disconnect").target(&request.guild_id);
    crate::audit::record(&s.app, &access, event).await;
    Ok(Json(s.account_view(&access).await?))
}
