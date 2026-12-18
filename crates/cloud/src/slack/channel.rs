//! A Zapper reading and posting in the one channel it is linked to. The
//! channel always comes from the link, never from the request, and posts no
//! person asked for are bounded here rather than by the Zapper's judgment.
use super::*;
use axum::{
    Json,
    extract::{Path, State},
    http::HeaderMap,
};
use sqlx::Row;
use std::collections::{HashMap, HashSet};
use zuse_protocol::slack::{
    Persona, UNPROMPTED_POSTS, ZapperSlackAction, ZapperSlackMessage, ZapperSlackMessages,
    ZapperSlackRequest, mirror_text, ts_millis,
};

/// Slack itself returns fewer to apps it rate-limits more strictly.
const PAGE: u32 = 50;
const TEXT_LIMIT: usize = 4_000;
const NAMES: usize = 25;
/// Unanswered posts stop counting after this long.
const UNANSWERED_MS: i64 = 30 * 24 * 60 * 60 * 1000;
const CLAIM_MS: i64 = 60_000;
/// Members of a private channel looked through for the person it is read for.
const MEMBER_PAGES: usize = 10;

/// The one channel this request may touch, resolved from its link.
struct Place {
    owner_key: String,
    team: String,
    channel: String,
    channel_name: String,
    /// A desktop chat posts in its linked thread, where replies reach it.
    home_thread: Option<String>,
    link: Option<String>,
    zapper: Option<(String, zuse_protocol::zappers::Zapper)>,
    persona: Option<Persona>,
}

fn ts_ok(ts: &str) -> bool {
    ts.len() <= 32
        && ts.split_once('.').is_some_and(|(seconds, fraction)| {
            !seconds.is_empty()
                && !fraction.is_empty()
                && (seconds.bytes().chain(fraction.bytes())).all(|b| b.is_ascii_digit())
        })
}
/// The people `<@U…>` mentions in a message name.
fn mentioned(text: &str) -> impl Iterator<Item = &str> {
    text.split("<@").skip(1).filter_map(|rest| {
        let (id, _) = rest.split_once('>')?;
        (!id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')).then_some(id)
    })
}
fn clip(text: &str) -> String {
    match text.char_indices().nth(TEXT_LIMIT) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}
fn not_linked() -> Json<Value> {
    Json(json!(ZapperSlackMessages::default()))
}

pub(super) async fn for_desktop(
    State(s): State<Slack>,
    headers: HeaderMap,
    Json(q): Json<ZapperSlackRequest>,
) -> Result<Json<Value>, ApiError> {
    let access = s.access(&headers).await?;
    if q.persona.as_ref().is_some_and(|p| !p.is_valid()) {
        return Err(ApiError::bad_request("slack_persona_invalid"));
    }
    let key = q.chat_key.as_deref().ok_or_else(invalid)?;
    let row = sqlx::query("SELECT link_id,team_id,channel_id,channel_name,thread_ts FROM zuse_rust_slack_links WHERE account_id=$1 AND actor_id=$2 AND chat_key=$3 AND sync")
        .bind(&access.owner_id).bind(&access.actor.account_id).bind(key)
        .fetch_optional(&s.pool).await?;
    let Some(row) = row else {
        return Ok(not_linked());
    };
    let link: String = row.get("link_id");
    let place = Place {
        owner_key: format!("link:{link}"),
        team: row.get("team_id"),
        channel: row.get("channel_id"),
        channel_name: row.get("channel_name"),
        home_thread: Some(row.get("thread_ts")),
        link: Some(link),
        zapper: None,
        persona: q.persona.clone(),
    };
    s.channel_request(&access, place, q).await.map(Json)
}

pub(super) async fn for_computer(
    State(s): State<Slack>,
    Path(workspace): Path<String>,
    headers: HeaderMap,
    Json(q): Json<ZapperSlackRequest>,
) -> Result<Json<Value>, ApiError> {
    let runtime = s.app.runtime.as_ref().ok_or_else(unavailable)?;
    let access = runtime
        .runtime_access(&workspace, crate::routes::runtime_bearer(&headers)?, now())
        .await?;
    let id = q.zapper_id.as_deref().ok_or_else(invalid)?;
    let row = sqlx::query("SELECT team_id,channel_id,channel_name FROM zuse_rust_slack_zappers WHERE workspace_id=$1 AND zapper_id=$2 AND account_id=$3")
        .bind(&workspace).bind(id).bind(&access.owner_id)
        .fetch_optional(&s.pool).await?;
    let Some(row) = row else {
        return Ok(not_linked());
    };
    let zapper = s.cloud_zapper(&access, &workspace, id).await?;
    let place = Place {
        owner_key: format!("zapper:{workspace}:{id}"),
        team: row.get("team_id"),
        channel: row.get("channel_id"),
        channel_name: row.get("channel_name"),
        home_thread: None,
        link: None,
        persona: Some(zappers::persona(&workspace, &zapper)),
        zapper: Some((workspace, zapper)),
    };
    s.channel_request(&access, place, q).await.map(Json)
}

impl Slack {
    async fn channel_request(
        &self,
        access: &Access,
        place: Place,
        q: ZapperSlackRequest,
    ) -> Result<Value, ApiError> {
        let install = self.install(&place.team).await?;
        self.may_read(access, &place, &install.token).await?;
        match q.request {
            ZapperSlackAction::Read { since } => {
                let page = self
                    .api(
                        &install.token,
                        "conversations.history",
                        json!({"channel":place.channel,"limit":PAGE}),
                    )
                    .await?;
                // Slack lists history newest first.
                let mut rows = page["messages"].as_array().cloned().unwrap_or_default();
                rows.reverse();
                self.messages(&place, &install.token, rows, since).await
            }
            ZapperSlackAction::Thread { thread } => {
                if !ts_ok(&thread) {
                    return Err(invalid());
                }
                let page = self
                    .api(
                        &install.token,
                        "conversations.replies",
                        json!({"channel":place.channel,"ts":thread,"limit":PAGE}),
                    )
                    .await?;
                let rows = page["messages"].as_array().cloned().unwrap_or_default();
                self.messages(&place, &install.token, rows, None).await
            }
            ZapperSlackAction::Post { text, thread } => {
                let message = PostMessage {
                    id: q.message_id,
                    text,
                    thread,
                    unprompted: q.unprompted,
                };
                self.channel_post(access, &place, &install.token, message)
                    .await
            }
        }
    }

    /// A private channel is read for someone only while they are in it.
    async fn may_read(&self, access: &Access, place: &Place, token: &str) -> Result<(), ApiError> {
        let info = self
            .api(
                token,
                "conversations.info",
                json!({"channel":place.channel}),
            )
            .await?;
        if info["channel"]["is_private"] != true {
            return Ok(());
        }
        let users: Vec<String> = sqlx::query_scalar("SELECT user_id FROM zuse_rust_slack_members WHERE team_id=$1 AND account_id=$2 AND actor_id=$3")
            .bind(&place.team).bind(&access.owner_id).bind(&access.actor.account_id)
            .fetch_all(&self.pool).await?;
        let mut cursor = String::new();
        for _ in 0..MEMBER_PAGES {
            if users.is_empty() {
                break;
            }
            let mut query = json!({"channel":place.channel,"limit":200});
            if !cursor.is_empty() {
                query["cursor"] = json!(cursor);
            }
            let page = self.api(token, "conversations.members", query).await?;
            if page["members"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .any(|member| users.iter().any(|user| user == member))
            {
                return Ok(());
            }
            cursor = page["response_metadata"]["next_cursor"]
                .as_str()
                .unwrap_or("")
                .to_owned();
            if cursor.is_empty() {
                break;
            }
        }
        Err(ApiError::forbidden("slack_channel_access_unavailable"))
    }

    async fn messages(
        &self,
        place: &Place,
        token: &str,
        rows: Vec<Value>,
        since: Option<i64>,
    ) -> Result<Value, ApiError> {
        let text = |v: &Value| v.as_str().unwrap_or("").to_owned();
        // What Zuse posted here itself is not news.
        let stamps: Vec<String> = rows
            .iter()
            .flat_map(|m| [text(&m["ts"]), text(&m["latest_reply"])])
            .filter(|ts| !ts.is_empty())
            .collect();
        let own: HashSet<String> = sqlx::query_scalar("SELECT ts FROM zuse_rust_slack_zapper_posts WHERE team_id=$1 AND channel_id=$2 AND ts=ANY($3) UNION SELECT thread_ts FROM zuse_rust_slack_links WHERE team_id=$1 AND channel_id=$2 AND thread_ts=ANY($3)")
            .bind(&place.team).bind(&place.channel).bind(&stamps)
            .fetch_all(&self.pool).await?.into_iter().collect();
        let bot: Option<String> =
            sqlx::query_scalar("SELECT bot_user_id FROM zuse_rust_slack_installs WHERE team_id=$1")
                .bind(&place.team)
                .fetch_optional(&self.pool)
                .await?;
        let ours = |m: &Value| {
            own.contains(m["ts"].as_str().unwrap_or(""))
                || (m["user"].is_string() && m["user"].as_str() == bot.as_deref())
        };
        let fresh = |m: &Value, since: i64| {
            let after = |ts: &Value| {
                ts.as_str().is_some_and(|ts| {
                    !own.contains(ts) && ts_millis(ts).is_some_and(|at| at > since)
                })
            };
            !ours(m) && (after(&m["ts"]) || after(&m["latest_reply"]))
        };
        let rows: Vec<Value> = rows
            .into_iter()
            .filter(|m| {
                m["subtype"].as_str().is_none_or(|kind| {
                    matches!(kind, "bot_message" | "file_share" | "thread_broadcast")
                })
            })
            .filter(|m| since.is_none_or(|since| fresh(m, since)))
            .collect();
        let mut names: HashMap<String, String> = HashMap::new();
        let people: Vec<&str> = rows
            .iter()
            .flat_map(|m| {
                (m["user"].as_str().into_iter()).chain(mentioned(m["text"].as_str().unwrap_or("")))
            })
            .collect();
        for user in people {
            if names.len() >= NAMES || names.contains_key(user) {
                continue;
            }
            // Names are cosmetic: a failed lookup leaves Slack's id.
            let name = self
                .api(token, "users.info", json!({"user":user}))
                .await
                .ok()
                .and_then(|v| links::display_name(&v["user"]))
                .unwrap_or_else(|| user.to_owned());
            names.insert(user.to_owned(), name);
        }
        let messages = rows
            .iter()
            .map(|m| {
                let user = m["user"].as_str();
                let mut body = text(&m["text"]);
                for (id, name) in &names {
                    body = body.replace(&format!("<@{id}>"), &format!("@{name}"));
                }
                ZapperSlackMessage {
                    ts: text(&m["ts"]),
                    author: m["username"]
                        .as_str()
                        .map(str::to_owned)
                        .or_else(|| user.map(|id| names.get(id).cloned().unwrap_or(id.into())))
                        .unwrap_or_else(|| "App".into()),
                    text: clip(&body),
                    from_app: m["bot_id"].as_str().is_some_and(|id| !id.is_empty()),
                    replies: m["reply_count"].as_u64().unwrap_or(0),
                    latest_reply: m["latest_reply"].as_str().map(str::to_owned),
                }
            })
            .collect();
        Ok(json!(ZapperSlackMessages {
            linked: true,
            channel: place.channel_name.clone(),
            messages,
        }))
    }

    async fn channel_post(
        &self,
        access: &Access,
        place: &Place,
        token: &str,
        message: PostMessage,
    ) -> Result<Value, ApiError> {
        let text = mirror_text(message.text.trim());
        if text.is_empty() || message.id.is_empty() || message.id.len() > 256 {
            return Err(invalid());
        }
        if message.thread.as_deref().is_some_and(|ts| !ts_ok(ts)) {
            return Err(invalid());
        }
        let refused = |reason: &str| Ok(json!({"linked":true,"posted":false,"reason":reason}));
        sqlx::query("DELETE FROM zuse_rust_slack_zapper_posts WHERE owner_key=$1 AND (created_at<$2 OR (message_id=$3 AND ts IS NULL AND created_at<$4))")
            .bind(&place.owner_key).bind(now() - UNANSWERED_MS).bind(&message.id).bind(now() - CLAIM_MS)
            .execute(&self.pool).await?;
        if message.unprompted {
            let waiting: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM zuse_rust_slack_zapper_posts WHERE owner_key=$1 AND unprompted AND NOT answered AND message_id<>$2")
                .bind(&place.owner_key).bind(&message.id).fetch_one(&self.pool).await?;
            if waiting >= UNPROMPTED_POSTS {
                return refused(
                    "Nobody has answered your last posts here, so Zuse holds unprompted posts until someone replies to one or mentions you.",
                );
            }
        }
        let thread = message.thread.clone().or(place.home_thread.clone());
        // Claim before posting, so a retry can't post twice.
        let (workspace, zapper) = match &place.zapper {
            Some((workspace, zapper)) => (Some(workspace), Some(&zapper.id)),
            None => (None, None),
        };
        let claimed = sqlx::query("INSERT INTO zuse_rust_slack_zapper_posts(owner_key,message_id,team_id,channel_id,thread_ts,unprompted,created_at,link_id,workspace_id,zapper_id) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) ON CONFLICT DO NOTHING")
            .bind(&place.owner_key).bind(&message.id).bind(&place.team).bind(&place.channel)
            .bind(&thread).bind(message.unprompted).bind(now()).bind(&place.link)
            .bind(workspace).bind(zapper)
            .execute(&self.pool).await?.rows_affected();
        if claimed == 0 {
            return refused(if message.unprompted {
                "You already posted in this turn. A turn nobody asked for can post once."
            } else {
                "This was already posted."
            });
        }
        let mut body = super::formatting::reply(json!({"channel":place.channel}), &text);
        if let Some(thread) = &thread {
            body["thread_ts"] = json!(thread);
        }
        self.persona_fields(place.persona.as_ref(), &mut body);
        let posted = self
            .post_message(token, body, true)
            .await
            .and_then(|v| v["ts"].as_str().map(str::to_owned).ok_or_else(unavailable));
        let ts = match posted {
            Ok(ts) => ts,
            Err(error) => {
                sqlx::query("DELETE FROM zuse_rust_slack_zapper_posts WHERE owner_key=$1 AND message_id=$2 AND ts IS NULL")
                    .bind(&place.owner_key).bind(&message.id).execute(&self.pool).await?;
                return Err(error);
            }
        };
        sqlx::query(
            "UPDATE zuse_rust_slack_zapper_posts SET ts=$3 WHERE owner_key=$1 AND message_id=$2",
        )
        .bind(&place.owner_key)
        .bind(&message.id)
        .bind(&ts)
        .execute(&self.pool)
        .await?;
        // A conversation the Zapper starts is its own: replies reach it without
        // a mention. One it joins stays theirs.
        if thread.is_none()
            && let Some((workspace, zapper)) = &place.zapper
        {
            sqlx::query("INSERT INTO zuse_rust_slack_threads(team_id,channel_id,thread_ts,account_id,actor_id,workspace_id,session_id,zapper_id) VALUES($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT DO NOTHING")
                .bind(&place.team).bind(&place.channel).bind(&ts).bind(&access.owner_id)
                .bind(&access.actor.account_id).bind(workspace).bind(&zapper.coordinator_chat_id)
                .bind(&zapper.id).execute(&self.pool).await?;
        }
        Ok(json!({"linked":true,"posted":true,"channel":place.channel_name,"ts":ts}))
    }

    /// A top-level mention answers only the selected cloud Zapper, not every
    /// Zapper in the channel. A thread reply is handled by note_answer below.
    pub(super) async fn note_zapper_mention(&self, e: &Event) -> Result<(), ApiError> {
        if let Some(id) = &e.zapper
            && e.ts == e.thread
        {
            sqlx::query("UPDATE zuse_rust_slack_zapper_posts SET answered=true WHERE team_id=$1 AND channel_id=$2 AND NOT answered AND workspace_id=$3 AND zapper_id=$4")
                .bind(&e.team).bind(&e.channel).bind(&e.workspace).bind(id)
                .execute(&self.pool).await?;
        }
        Ok(())
    }

    /// Desktop links still use the shared app mention. Thread replies answer
    /// posts in that thread regardless of where their Zapper runs.
    pub(super) async fn note_answer(&self, body: &Value, bot: &str) -> Result<(), ApiError> {
        let event = &body["event"];
        let person = event["bot_id"].as_str().is_none_or(str::is_empty)
            && event["user"]
                .as_str()
                .is_some_and(|user| !user.is_empty() && user != bot);
        let mention = event["type"] == "app_mention";
        let thread = event["thread_ts"].as_str();
        if !person || !(mention || (event["type"] == "message" && thread.is_some())) {
            return Ok(());
        }
        sqlx::query("UPDATE zuse_rust_slack_zapper_posts SET answered=true WHERE team_id=$1 AND channel_id=$2 AND NOT answered AND (($3 AND link_id IS NOT NULL) OR COALESCE(thread_ts,ts)=$4)")
            .bind(body["team_id"].as_str().unwrap_or("")).bind(event["channel"].as_str().unwrap_or(""))
            .bind(mention).bind(thread).execute(&self.pool).await?;
        Ok(())
    }
}

struct PostMessage {
    id: String,
    text: String,
    thread: Option<String>,
    unprompted: bool,
}

#[test]
fn only_slack_message_ids_reach_slack() {
    assert!(ts_ok("1793296801.000001"));
    for bad in ["", "1793296801", ".1", "1.", "1.2&x=1", "a.b"] {
        assert!(!ts_ok(bad), "{bad}");
    }
    assert_eq!(
        mentioned("<@U1> and <@U2>, not <#C1> or <@bad id>").collect::<Vec<_>>(),
        ["U1", "U2"]
    );
    assert_eq!(ts_millis("1793296801.120001"), Some(1_793_296_801_120));
}
