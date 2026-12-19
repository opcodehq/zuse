//! A cloud Zapper reading and posting in Discord channels across its connected
//! server(s), with unprompted posts bounded here just like Slack.
use super::*;
use axum::{
    Json,
    extract::{Path, State},
    http::HeaderMap,
};
use sqlx::Row;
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

fn id_ok(id: &str) -> bool {
    !id.is_empty() && id.len() <= 32 && id.bytes().all(|b| b.is_ascii_digit())
}

fn clip(text: &str) -> String {
    match text.char_indices().nth(TEXT_LIMIT) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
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
    let Some(bot) = d.resolve_bot(&access, &workspace, zapper_id).await? else {
        return Ok(not_linked());
    };
    let zapper = d.cloud_zapper(&access, &workspace, zapper_id).await?;
    d.channel_request(&bot, &workspace, &zapper, q)
        .await
        .map(Json)
}

impl Discord {
    async fn resolve_bot(
        &self,
        access: &Access,
        workspace: &str,
        zapper_id: &str,
    ) -> Result<Option<ConnectedBot>, ApiError> {
        // Dedicated bot for this Zapper first.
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
            let guilds = self
                .api(&token, Method::GET, "/users/@me/guilds", None)
                .await
                .ok()
                .and_then(|v| v.as_array().cloned())
                .unwrap_or_default()
                .into_iter()
                .filter_map(|g| {
                    Some((
                        g["id"].as_str()?.to_owned(),
                        g["name"].as_str().unwrap_or("").to_owned(),
                    ))
                })
                .collect();
            return Ok(Some(ConnectedBot {
                bot_id,
                token,
                shared: false,
                guilds,
            }));
        }

        // Otherwise check servers where this Zapper is placed through the shared bot.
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
        let Some(first) = rows.first() else {
            return Ok(None);
        };
        let bot_id: String = first.get("bot_id");
        let sealed: String = first.get("credentials");
        let token: String = self.open(&bot_context(&bot_id), &sealed)?;
        let guilds = rows
            .into_iter()
            .map(|r| (r.get("guild_id"), r.get("guild_name")))
            .collect();
        Ok(Some(ConnectedBot {
            bot_id,
            token,
            shared: true,
            guilds,
        }))
    }

    async fn list_channels(&self, bot: &ConnectedBot) -> Vec<ZapperDiscordChannel> {
        let mut out = Vec::new();
        for (guild_id, guild_name) in &bot.guilds {
            let Ok(val) = self
                .api(
                    &bot.token,
                    Method::GET,
                    &format!("/guilds/{guild_id}/channels"),
                    None,
                )
                .await
            else {
                continue;
            };
            for ch in val.as_array().into_iter().flatten() {
                // 0 = GUILD_TEXT, 5 = GUILD_ANNOUNCEMENT
                if !matches!(ch["type"].as_i64(), Some(0 | 5)) {
                    continue;
                }
                let Some(id) = ch["id"].as_str() else {
                    continue;
                };
                let name = ch["name"].as_str().unwrap_or(id).to_owned();
                out.push(ZapperDiscordChannel {
                    id: id.to_owned(),
                    name,
                    server: guild_name.clone(),
                });
            }
        }
        out
    }

    async fn fetch_messages(
        &self,
        bot: &ConnectedBot,
        channel: &ZapperDiscordChannel,
        since: Option<i64>,
    ) -> Vec<ZapperDiscordMessage> {
        let Ok(val) = self
            .api(
                &bot.token,
                Method::GET,
                &format!("/channels/{}/messages?limit={PAGE}", channel.id),
                None,
            )
            .await
        else {
            return Vec::new();
        };
        let mut rows = val.as_array().cloned().unwrap_or_default();
        rows.reverse();
        rows.into_iter()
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
            .collect()
    }

    async fn channel_request(
        &self,
        bot: &ConnectedBot,
        workspace: &str,
        zapper: &Zapper,
        q: ZapperDiscordRequest,
    ) -> Result<Value, ApiError> {
        let channels = self.list_channels(bot).await;
        match q.request {
            ZapperDiscordAction::Channels => Ok(json!({
                "linked": true,
                "channels": channels,
            })),
            ZapperDiscordAction::Read {
                channel: Some(ch_id),
                since,
            } => {
                if !id_ok(&ch_id) {
                    return Err(invalid());
                }
                let channel = channels
                    .iter()
                    .find(|c| c.id == ch_id || c.name.eq_ignore_ascii_case(&ch_id))
                    .ok_or_else(|| ApiError::forbidden("discord_channel_not_connected"))?;
                let messages = self.fetch_messages(bot, channel, since).await;
                Ok(json!(ZapperDiscordMessages {
                    linked: true,
                    channels: vec![channel.clone()],
                    messages,
                }))
            }
            ZapperDiscordAction::Read {
                channel: None,
                since,
            } => {
                let mut all = Vec::new();
                for ch in channels.iter().take(MAX_CHECK_IN_CHANNELS) {
                    all.extend(self.fetch_messages(bot, ch, since).await);
                }
                all.sort_by_key(|m| m.created_at_ms);
                Ok(json!(ZapperDiscordMessages {
                    linked: true,
                    channels,
                    messages: all,
                }))
            }
            ZapperDiscordAction::Post {
                channel: ch_id,
                text,
                thread,
            } => {
                if !id_ok(&ch_id) || thread.as_deref().is_some_and(|t| !id_ok(t)) {
                    return Err(invalid());
                }
                let channel = channels
                    .iter()
                    .find(|c| c.id == ch_id || c.name.eq_ignore_ascii_case(&ch_id))
                    .ok_or_else(|| ApiError::forbidden("discord_channel_not_connected"))?;
                let text = clip(text.trim());
                if text.is_empty() || q.message_id.is_empty() || q.message_id.len() > 256 {
                    return Err(invalid());
                }
                let owner_key = format!("zapper:{workspace}:{}:{}", zapper.id, channel.id);
                let refused =
                    |reason: &str| Ok(json!({"linked":true,"posted":false,"reason":reason}));
                sqlx::query("DELETE FROM zuse_rust_discord_zapper_posts WHERE owner_key=$1 AND (created_at<$2 OR (message_id=$3 AND discord_message_id IS NULL AND created_at<$4))")
                    .bind(&owner_key)
                    .bind(now() - UNANSWERED_MS)
                    .bind(&q.message_id)
                    .bind(now() - CLAIM_MS)
                    .execute(&self.pool)
                    .await?;
                if q.unprompted {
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
                let content = if bot.shared {
                    format!("**{}:** {text}", zapper.config.name)
                } else {
                    text
                };
                let posted = self
                    .api(
                        &bot.token,
                        Method::POST,
                        &format!("/channels/{target_channel}/messages"),
                        Some(json!({"content": content})),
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

    /// Reset unanswered unprompted Discord posts when a person talks to this Zapper in `channel`.
    pub(super) async fn note_discord_answer(
        &self,
        bot_id: &str,
        channel_id: &str,
        workspace_id: &str,
        zapper_id: &str,
    ) {
        let _ = sqlx::query("UPDATE zuse_rust_discord_zapper_posts SET answered=true WHERE bot_id=$1 AND channel_id=$2 AND workspace_id=$3 AND zapper_id=$4 AND NOT answered")
            .bind(bot_id)
            .bind(channel_id)
            .bind(workspace_id)
            .bind(zapper_id)
            .execute(&self.pool)
            .await;
    }
}
