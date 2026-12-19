//! A cloud Zapper reading and posting in Discord channels across its connected
//! server(s), with unprompted posts bounded here just like Slack.
use super::*;
use axum::{
    Json,
    extract::{Path, State},
    http::HeaderMap,
};
use sqlx::Row;
use std::collections::HashSet;
use zuse_protocol::discord::{
    UNPROMPTED_POSTS, ZapperDiscordAction, ZapperDiscordChannel, ZapperDiscordMessage,
    ZapperDiscordMessages, ZapperDiscordRequest, snowflake_millis,
};
use zuse_protocol::zappers::Zapper;

const PAGE: usize = 50;
const MAX_CHECK_IN_CHANNELS: usize = 10;
const TEXT_LIMIT: usize = 1_900;
const UNANSWERED_MS: i64 = 30 * 24 * 60 * 60 * 1000;
const CLAIM_MS: i64 = 60_000;

struct ConnectedBot {
    bot_id: String,
    token: String,
    shared: bool,
    guilds: Vec<(String, String)>,
}

struct ResolvedChannel {
    channel: ZapperDiscordChannel,
    bot_index: usize,
}

fn id_ok(id: &str) -> bool {
    !id.is_empty() && id.len() <= 32 && id.bytes().all(|b| b.is_ascii_digit())
}

fn clip(text: &str) -> String {
    match text.char_indices().nth(TEXT_LIMIT) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

/// Deterministic numeric Discord nonce derived from `message_id` (<= 20 digits)
/// so retries after a lost HTTP response are deduplicated by Discord.
fn discord_nonce(message_id: &str) -> String {
    let digest = Sha256::digest(message_id.as_bytes());
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&digest[..8]);
    u64::from_be_bytes(bytes).to_string()
}

fn not_linked() -> Json<Value> {
    Json(json!(ZapperDiscordMessages::default()))
}

pub(super) async fn for_computer(
    State(d): State<Discord>,
    Path(workspace): Path<String>,
    headers: HeaderMap,
    Json(q): Json<ZapperDiscordRequest>,
) -> Result<Json<Value>, ApiError> {
    let runtime = d.app.runtime.as_ref().ok_or_else(unavailable)?;
    let access = runtime
        .runtime_access(&workspace, crate::routes::runtime_bearer(&headers)?, now())
        .await?;
    let zapper_id = q.zapper_id.as_deref().ok_or_else(invalid)?;
    let bots = d.resolve_bots(&access, &workspace, zapper_id).await?;
    if bots.is_empty() {
        return Ok(not_linked());
    }
    let zapper = d.cloud_zapper(&access, &workspace, zapper_id).await?;
    d.channel_request(&bots, &workspace, &zapper, q)
        .await
        .map(Json)
}

impl Discord {
    async fn resolve_bots(
        &self,
        access: &Access,
        workspace: &str,
        zapper_id: &str,
    ) -> Result<Vec<ConnectedBot>, ApiError> {
        let mut bots = Vec::new();
        // Dedicated bot for this Zapper (if connected).
        if let Some(row) = sqlx::query(
            "SELECT bot_id, credentials FROM zuse_rust_discord_bots WHERE workspace_id=$1 AND zapper_id=$2 AND account_id=$3",
        )
        .bind(workspace)
        .bind(zapper_id)
        .bind(&access.owner_id)
        .fetch_optional(&self.pool)
        .await?
        {
            let bot_id: String = row.get("bot_id");
            let sealed: String = row.get("credentials");
            let token: String = self.open(&bot_context(&bot_id), &sealed)?;
            let guilds_val = self
                .api(&token, Method::GET, "/users/@me/guilds", None)
                .await
                .map_err(ApiError::from)?;
            let guilds = guilds_val
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter_map(|g| {
                    Some((
                        g["id"].as_str()?.to_owned(),
                        g["name"].as_str().unwrap_or("").to_owned(),
                    ))
                })
                .collect();
            bots.push(ConnectedBot {
                bot_id,
                token,
                shared: false,
                guilds,
            });
        }

        // Also include servers where this Zapper is placed through the shared bot.
        let rows = sqlx::query(
            "SELECT b.bot_id, b.credentials, s.guild_id, s.guild_name \
             FROM zuse_rust_discord_zappers z \
             JOIN zuse_rust_discord_servers s USING(guild_id) \
             JOIN zuse_rust_discord_bots b USING(bot_id) \
             WHERE z.workspace_id=$1 AND z.zapper_id=$2 AND s.account_id=$3 \
             ORDER BY lower(s.guild_name), s.guild_id",
        )
        .bind(workspace)
        .bind(zapper_id)
        .bind(&access.owner_id)
        .fetch_all(&self.pool)
        .await?;
        if let Some(first) = rows.first() {
            let bot_id: String = first.get("bot_id");
            let sealed: String = first.get("credentials");
            let token: String = self.open(&bot_context(&bot_id), &sealed)?;
            let guilds = rows
                .into_iter()
                .map(|r| (r.get("guild_id"), r.get("guild_name")))
                .collect();
            bots.push(ConnectedBot {
                bot_id,
                token,
                shared: true,
                guilds,
            });
        }
        Ok(bots)
    }

    async fn list_channels(&self, bots: &[ConnectedBot]) -> Result<Vec<ResolvedChannel>, ApiError> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let mut last_error: Option<ApiError> = None;
        let mut any_guild_succeeded = false;
        let mut total_guilds = 0;

        for (bot_index, bot) in bots.iter().enumerate() {
            for (guild_id, guild_name) in &bot.guilds {
                total_guilds += 1;
                match self
                    .api(
                        &bot.token,
                        Method::GET,
                        &format!("/guilds/{guild_id}/channels"),
                        None,
                    )
                    .await
                {
                    Ok(val) => {
                        any_guild_succeeded = true;
                        for ch in val.as_array().into_iter().flatten() {
                            // 0 = GUILD_TEXT, 5 = GUILD_ANNOUNCEMENT
                            if !matches!(ch["type"].as_i64(), Some(0 | 5)) {
                                continue;
                            }
                            let Some(id) = ch["id"].as_str() else {
                                continue;
                            };
                            if !seen.insert(id.to_owned()) {
                                continue;
                            }
                            let name = ch["name"].as_str().unwrap_or(id).to_owned();
                            out.push(ResolvedChannel {
                                channel: ZapperDiscordChannel {
                                    id: id.to_owned(),
                                    name,
                                    server: guild_name.clone(),
                                },
                                bot_index,
                            });
                        }
                    }
                    Err(refusal) => {
                        tracing::warn!(guild = %guild_id, status = refusal.status, "Failed to list Discord channels");
                        last_error = Some(refusal.into());
                    }
                }
            }
        }
        if total_guilds > 0 && !any_guild_succeeded {
            return Err(last_error.unwrap_or_else(unavailable));
        }
        Ok(out)
    }

    async fn fetch_messages(
        &self,
        bot: &ConnectedBot,
        channel: &ZapperDiscordChannel,
        since: Option<i64>,
    ) -> Result<Vec<ZapperDiscordMessage>, ApiError> {
        let val = self
            .api(
                &bot.token,
                Method::GET,
                &format!("/channels/{}/messages?limit={PAGE}", channel.id),
                None,
            )
            .await
            .map_err(ApiError::from)?;
        let mut rows = val.as_array().cloned().unwrap_or_default();
        rows.reverse();
        Ok(rows
            .into_iter()
            .filter_map(|m| {
                let id = m["id"].as_str()?.to_owned();
                let created_at_ms = snowflake_millis(&id).unwrap_or(0);
                if since.is_some_and(|s| created_at_ms <= s) {
                    return None;
                }
                // Skip our own bot's posts so check-ins never wake on themselves.
                if m["author"]["id"].as_str() == Some(bot.bot_id.as_str()) {
                    return None;
                }
                let text = m["content"].as_str().unwrap_or("").trim();
                if text.is_empty() {
                    return None;
                }
                let author = gateway::display_name(&m["author"]);
                Some(ZapperDiscordMessage {
                    id,
                    channel_id: channel.id.clone(),
                    channel: channel.name.clone(),
                    author,
                    text: clip(text),
                    created_at_ms,
                    from_app: m["author"]["bot"] == true
                        || m.get("webhook_id").is_some_and(|w| !w.is_null()),
                })
            })
            .collect())
    }

    /// Resolve a channel selector by ID or name (optional leading `#`) against authorized channels.
    fn find_channel<'a>(
        channels: &'a [ResolvedChannel],
        selector: &str,
    ) -> Result<&'a ResolvedChannel, ApiError> {
        let trimmed = selector.trim();
        let bare = trimmed.trim_start_matches('#');
        if bare.is_empty() || bare.len() > 100 {
            return Err(invalid());
        }
        channels
            .iter()
            .find(|c| c.channel.id == bare || c.channel.name.eq_ignore_ascii_case(bare))
            .ok_or_else(|| ApiError::forbidden("discord_channel_not_connected"))
    }

    async fn channel_request(
        &self,
        bots: &[ConnectedBot],
        workspace: &str,
        zapper: &Zapper,
        q: ZapperDiscordRequest,
    ) -> Result<Value, ApiError> {
        let resolved = self.list_channels(bots).await?;
        let public_channels: Vec<ZapperDiscordChannel> =
            resolved.iter().map(|r| r.channel.clone()).collect();
        match q.request {
            ZapperDiscordAction::Channels => Ok(json!({
                "linked": true,
                "channels": public_channels,
            })),
            ZapperDiscordAction::Read {
                channel: Some(selector),
                since,
            } => {
                let entry = Self::find_channel(&resolved, &selector)?;
                let bot = &bots[entry.bot_index];
                let messages = self.fetch_messages(bot, &entry.channel, since).await?;
                Ok(json!(ZapperDiscordMessages {
                    linked: true,
                    channels: vec![entry.channel.clone()],
                    messages,
                }))
            }
            ZapperDiscordAction::Read {
                channel: None,
                since,
            } => {
                let mut all = Vec::new();
                let mut any_ok = false;
                let mut last_error: Option<ApiError> = None;
                let targets: Vec<&ResolvedChannel> =
                    resolved.iter().take(MAX_CHECK_IN_CHANNELS).collect();
                for entry in &targets {
                    let bot = &bots[entry.bot_index];
                    match self.fetch_messages(bot, &entry.channel, since).await {
                        Ok(msgs) => {
                            any_ok = true;
                            all.extend(msgs);
                        }
                        Err(err) => {
                            tracing::warn!(channel = %entry.channel.id, code = err.code, "Failed to read Discord channel");
                            last_error = Some(err);
                        }
                    }
                }
                if !targets.is_empty() && !any_ok {
                    return Err(last_error.unwrap_or_else(unavailable));
                }
                all.sort_by_key(|m| m.created_at_ms);
                Ok(json!(ZapperDiscordMessages {
                    linked: true,
                    channels: public_channels,
                    messages: all,
                }))
            }
            ZapperDiscordAction::Post {
                channel: selector,
                text,
                thread,
            } => {
                let entry = Self::find_channel(&resolved, &selector)?;
                let bot = &bots[entry.bot_index];
                let channel = &entry.channel;
                if let Some(thread_id) = thread.as_deref() {
                    if !id_ok(thread_id) {
                        return Err(invalid());
                    }
                    // Verify the thread actually belongs to this authorized parent channel
                    // before claiming or posting (prevents cross-server/cross-channel posting).
                    let meta = self
                        .api(
                            &bot.token,
                            Method::GET,
                            &format!("/channels/{thread_id}"),
                            None,
                        )
                        .await
                        .map_err(|_| ApiError::forbidden("discord_thread_not_in_channel"))?;
                    // 10 = ANNOUNCEMENT_THREAD, 11 = PUBLIC_THREAD, 12 = PRIVATE_THREAD
                    let is_thread = matches!(meta["type"].as_i64(), Some(10 | 11 | 12));
                    let same_parent = meta["parent_id"].as_str() == Some(channel.id.as_str());
                    if !is_thread || !same_parent {
                        return Err(ApiError::forbidden("discord_thread_not_in_channel"));
                    }
                }
                let raw_text = text.trim();
                if raw_text.is_empty() || q.message_id.is_empty() || q.message_id.len() > 256 {
                    return Err(invalid());
                }
                let owner_key = format!("zapper:{workspace}:{}:{}", zapper.id, channel.id);
                let refused =
                    |reason: &str| Ok(json!({"linked":true,"posted":false,"reason":reason}));
                sqlx::query("DELETE FROM zuse_rust_discord_zapper_posts WHERE (owner_key=$1 AND created_at<$2) OR (workspace_id=$3 AND zapper_id=$4 AND message_id=$5 AND discord_message_id IS NULL AND created_at<$6)")
                    .bind(&owner_key)
                    .bind(now() - UNANSWERED_MS)
                    .bind(workspace)
                    .bind(&zapper.id)
                    .bind(&q.message_id)
                    .bind(now() - CLAIM_MS)
                    .execute(&self.pool)
                    .await?;
                if q.unprompted {
                    // Enforce at most one unprompted post per turn across ALL Discord channels.
                    let already_in_turn: bool = sqlx::query_scalar(
                        "SELECT EXISTS(SELECT 1 FROM zuse_rust_discord_zapper_posts WHERE workspace_id=$1 AND zapper_id=$2 AND message_id=$3)",
                    )
                    .bind(workspace)
                    .bind(&zapper.id)
                    .bind(&q.message_id)
                    .fetch_one(&self.pool)
                    .await?;
                    if already_in_turn {
                        return refused(
                            "You already posted in this turn. A turn nobody asked for can post once.",
                        );
                    }
                    let waiting: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM zuse_rust_discord_zapper_posts WHERE owner_key=$1 AND unprompted AND NOT answered AND message_id<>$2")
                        .bind(&owner_key)
                        .bind(&q.message_id)
                        .fetch_one(&self.pool)
                        .await?;
                    if waiting >= UNPROMPTED_POSTS {
                        return refused(
                            "Nobody has answered your last posts here, so Zuse holds unprompted posts until someone replies or mentions you.",
                        );
                    }
                }
                let claimed = sqlx::query("INSERT INTO zuse_rust_discord_zapper_posts(owner_key,message_id,bot_id,channel_id,thread_id,unprompted,created_at,workspace_id,zapper_id) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9) ON CONFLICT DO NOTHING")
                    .bind(&owner_key)
                    .bind(&q.message_id)
                    .bind(&bot.bot_id)
                    .bind(&channel.id)
                    .bind(&thread)
                    .bind(q.unprompted)
                    .bind(now())
                    .bind(workspace)
                    .bind(&zapper.id)
                    .execute(&self.pool)
                    .await?
                    .rows_affected();
                if claimed == 0 {
                    return refused(if q.unprompted {
                        "You already posted in this turn. A turn nobody asked for can post once."
                    } else {
                        "This was already posted."
                    });
                }
                let target_channel = thread.as_deref().unwrap_or(&channel.id);
                // Clip after adding the shared-bot prefix so content stays well under Discord's 2000-char limit.
                let content = clip(&if bot.shared {
                    format!("**{}:** {raw_text}", zapper.config.name)
                } else {
                    raw_text.to_owned()
                });
                let nonce = discord_nonce(&q.message_id);
                let posted = self
                    .api(
                        &bot.token,
                        Method::POST,
                        &format!("/channels/{target_channel}/messages"),
                        Some(json!({
                            "content": content,
                            "nonce": nonce,
                            "enforce_nonce": true,
                            "allowed_mentions": {"parse": []},
                        })),
                    )
                    .await
                    .map_err(ApiError::from)
                    .and_then(|v| v["id"].as_str().map(str::to_owned).ok_or_else(unavailable));
                let msg_id = match posted {
                    Ok(id) => id,
                    Err(error) => {
                        sqlx::query("DELETE FROM zuse_rust_discord_zapper_posts WHERE owner_key=$1 AND message_id=$2 AND discord_message_id IS NULL")
                            .bind(&owner_key)
                            .bind(&q.message_id)
                            .execute(&self.pool)
                            .await?;
                        return Err(error);
                    }
                };
                sqlx::query("UPDATE zuse_rust_discord_zapper_posts SET discord_message_id=$3 WHERE owner_key=$1 AND message_id=$2")
                    .bind(&owner_key)
                    .bind(&q.message_id)
                    .bind(&msg_id)
                    .execute(&self.pool)
                    .await?;
                Ok(json!({
                    "linked": true,
                    "posted": true,
                    "channel": channel.name,
                    "id": msg_id,
                }))
            }
        }
    }

    /// Reset unanswered unprompted Discord posts when a person talks to this
    /// Zapper in `parent_channel` or its `reply_channel` (thread).
    pub(super) async fn note_discord_answer(
        &self,
        bot_id: &str,
        parent_channel: &str,
        reply_channel: Option<&str>,
        workspace_id: &str,
        zapper_id: &str,
    ) {
        let reply = reply_channel.unwrap_or(parent_channel);
        let _ = sqlx::query("UPDATE zuse_rust_discord_zapper_posts SET answered=true WHERE bot_id=$1 AND (channel_id=$2 OR channel_id=$3 OR thread_id=$3) AND workspace_id=$4 AND zapper_id=$5 AND NOT answered")
            .bind(bot_id)
            .bind(parent_channel)
            .bind(reply)
            .bind(workspace_id)
            .bind(zapper_id)
            .execute(&self.pool)
            .await;
    }
}
