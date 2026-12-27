//! One gateway connection per bot. A lease decides which replica holds it.
use super::*;
use futures::{SinkExt, StreamExt};
use sqlx::Row;
use std::collections::HashMap;
use tokio_rustls::rustls;
use tokio_tungstenite::{
    Connector, connect_async_tls_with_config,
    tungstenite::{Message, protocol::frame::CloseFrame},
};

/// Only for the shared bot: notices when it leaves a server.
const GUILDS: u64 = 1;
const GUILD_MESSAGES: u64 = 1 << 9;
const DIRECT_MESSAGES: u64 = 1 << 12;
const MESSAGE_CONTENT: u64 = 1 << 15;

const LEASE_MS: i64 = 60_000;
const TICK: Duration = Duration::from_secs(5);
/// Discord resets a token after 1,000 sign-ins a day, so a connection that
/// keeps dropping must slow down well before that.
const MAX_BACKOFF: Duration = Duration::from_secs(300);
const STABLE: Duration = Duration::from_secs(120);

/// Where to continue after a drop or a restart.
#[derive(Clone, Serialize, Deserialize)]
struct Resume {
    session: String,
    url: String,
    sequence: i64,
}
struct Bot {
    id: String,
    generation: String,
    token: String,
    content: bool,
    shared: bool,
    resume: Option<Resume>,
}
#[derive(Debug, PartialEq, Eq)]
enum End {
    /// Connect again, continuing where this left off when possible.
    Reconnect,
    /// Discord will keep refusing this bot until its owner acts.
    Refused(&'static str),
}

/// Stops the connection when its entry is dropped.
pub(super) struct Running {
    generation: String,
    lease_until: i64,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Running {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Discord {
    pub(super) async fn run_gateways(&self, wakeups: Arc<crate::db::wake::Wakeups>) {
        use crate::db::wake::{IDLE_WITH_LISTEN_MS, Reason, Work, sleep_or_notify};
        let mut changes = wakeups.subscribe();
        let mut running = HashMap::new();
        let mut next = 0;
        loop {
            if now() >= next || running.values().any(|run: &Running| run.task.is_finished()) {
                let tick = now() + TICK.as_millis() as i64;
                next = match self.hold_gateways(&mut running).await {
                    Ok(due) if wakeups.enabled() && !wakeups.degraded() => {
                        let idle = now() + IDLE_WITH_LISTEN_MS as i64;
                        due.map_or(idle, |due| due.min(idle))
                    }
                    Ok(_) => tick,
                    Err(error) => {
                        tracing::warn!(code = error.code, "Discord gateway leases deferred");
                        let time = now();
                        running.retain(|_, run| run.lease_until > time && !run.task.is_finished());
                        tick
                    }
                };
            }
            // Only this process's own connections are looked at every tick.
            if let Reason::Notify(_) =
                sleep_or_notify(&mut changes, &[Work::Discord], TICK, Reason::Idle).await
            {
                next = 0;
            }
        }
    }
    /// Claim free bots, keep the leases held here and drop connections whose
    /// bot was removed, refused or given a new token. Returns when the next
    /// lease is to be renewed, or runs out elsewhere.
    pub(super) async fn hold_gateways(
        &self,
        running: &mut HashMap<String, Running>,
    ) -> Result<Option<i64>, ApiError> {
        let time = now();
        sqlx::query("UPDATE zuse_rust_discord_bots SET lease_owner=$1,lease_until=$2 WHERE status IN ('connecting','online') AND ((lease_owner=$1 AND lease_until<$3) OR lease_until<$4)")
            .bind(&self.holder).bind(time + LEASE_MS).bind(time + LEASE_MS / 2).bind(time).execute(&self.pool).await?;
        let rows = sqlx::query("SELECT bot_id,generation,credentials,content_intent,resume,lease_until,zapper_id IS NULL AS shared FROM zuse_rust_discord_bots WHERE lease_owner=$1 AND status IN ('connecting','online')")
            .bind(&self.holder).fetch_all(&self.pool).await?;
        let held: HashMap<String, (String, i64)> = rows
            .iter()
            .map(|row| {
                (
                    row.get("bot_id"),
                    (row.get("generation"), row.get("lease_until")),
                )
            })
            .collect();
        running.retain(|id, run| {
            let Some((generation, until)) = held.get(id) else {
                return false;
            };
            if generation != &run.generation || run.task.is_finished() {
                return false;
            }
            run.lease_until = *until;
            true
        });
        for row in rows {
            let id: String = row.get("bot_id");
            if running.contains_key(&id) {
                continue;
            }
            let context = bot_context(&id);
            let bot = Bot {
                token: match self.open(&context, &row.get::<String, _>("credentials")) {
                    Ok(token) => token,
                    Err(_) => {
                        tracing::warn!("Discord bot credentials cannot be opened");
                        continue;
                    }
                },
                generation: row.get("generation"),
                content: row.get("content_intent"),
                shared: row.get("shared"),
                resume: row
                    .get::<Option<String>, _>("resume")
                    .and_then(|sealed| self.open(&context, &sealed).ok()),
                id: id.clone(),
            };
            let generation = bot.generation.clone();
            let lease_until: i64 = row.get("lease_until");
            let service = self.clone();
            running.insert(
                id,
                Running {
                    generation,
                    lease_until,
                    task: tokio::spawn(async move { service.keep_connected(bot).await }),
                },
            );
        }
        Ok(sqlx::query_scalar("SELECT min(CASE WHEN lease_owner=$1 THEN lease_until-$2 ELSE lease_until END)+1 FROM zuse_rust_discord_bots WHERE status IN ('connecting','online')")
            .bind(&self.holder).bind(LEASE_MS / 2).fetch_one(&self.pool).await?)
    }
    async fn keep_connected(&self, mut bot: Bot) {
        let mut failures = 0u32;
        loop {
            let started = tokio::time::Instant::now();
            match self.session(&mut bot).await {
                End::Refused(status) => {
                    if self.set_status(&bot, status).await.is_ok() {
                        return;
                    }
                }
                End::Reconnect => {}
            }
            failures = if started.elapsed() >= STABLE {
                0
            } else {
                failures + 1
            };
            let delay = Duration::from_secs(2u64.pow(failures.min(9))).min(MAX_BACKOFF);
            tokio::time::sleep(delay).await;
        }
    }
    async fn set_status(&self, bot: &Bot, status: &str) -> Result<(), ApiError> {
        sqlx::query("UPDATE zuse_rust_discord_bots SET status=$3,content_intent=$4 WHERE bot_id=$1 AND generation=$2 AND status IN ('connecting','online')")
            .bind(&bot.id).bind(&bot.generation).bind(status).bind(bot.content).execute(&self.pool).await?;
        Ok(())
    }
    async fn save_resume(&self, bot: &Bot) -> Result<(), ApiError> {
        let sealed = bot
            .resume
            .as_ref()
            .map(|resume| self.seal(&bot_context(&bot.id), resume))
            .transpose()?;
        sqlx::query(
            "UPDATE zuse_rust_discord_bots SET resume=$3 WHERE bot_id=$1 AND generation=$2",
        )
        .bind(&bot.id)
        .bind(&bot.generation)
        .bind(sealed)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
    /// One connection, from dialling to its end.
    async fn session(&self, bot: &mut Bot) -> End {
        let origin = bot
            .resume
            .as_ref()
            .map_or(&self.gateway_origin, |resume| &resume.url)
            .trim_end_matches('/')
            .to_owned();
        let dial = connect_async_tls_with_config(
            format!("{origin}/?v=10&encoding=json"),
            None,
            false,
            Some(Connector::Rustls(tls())),
        );
        let Ok(Ok((mut socket, _))) = tokio::time::timeout(Duration::from_secs(20), dial).await
        else {
            // The resume address may be gone for good; the main one never is
            // and it can continue the same session.
            if let Some(resume) = &mut bot.resume {
                resume.url.clone_from(&self.gateway_origin);
            }
            return End::Reconnect;
        };
        // The first beat is due after a random part of the interval; until
        // Discord says how long that is, this is the wait for its greeting.
        let mut beat = Box::pin(tokio::time::sleep(Duration::from_secs(20)));
        let mut interval = None;
        let mut acknowledged = true;
        loop {
            tokio::select! {
                () = &mut beat => {
                    let Some(every) = interval else { return End::Reconnect };
                    if !acknowledged {
                        return End::Reconnect;
                    }
                    acknowledged = false;
                    if socket.send(heartbeat(bot)).await.is_err() {
                        return End::Reconnect;
                    }
                    beat.as_mut().reset(tokio::time::Instant::now() + every);
                    let _ = self.save_resume(bot).await;
                }
                frame = socket.next() => {
                    let text = match frame {
                        Some(Ok(Message::Text(text))) => text,
                        Some(Ok(Message::Close(frame))) => return closed(bot, frame.as_ref()),
                        Some(Ok(_)) => continue,
                        Some(Err(_)) | None => return End::Reconnect,
                    };
                    let Ok(event) = serde_json::from_str::<Value>(&text) else { continue };
                    match event["op"].as_i64() {
                        Some(10) => {
                            let every = Duration::from_millis(
                                event["d"]["heartbeat_interval"].as_u64().unwrap_or(41_250).clamp(1_000, 300_000),
                            );
                            interval = Some(every);
                            beat.as_mut().reset(tokio::time::Instant::now() + every.mul_f64(jitter()));
                            if socket.send(introduce(bot)).await.is_err() {
                                return End::Reconnect;
                            }
                        }
                        Some(11) => acknowledged = true,
                        Some(1) => {
                            if socket.send(heartbeat(bot)).await.is_err() {
                                return End::Reconnect;
                            }
                        }
                        Some(7) => return End::Reconnect,
                        Some(9) => {
                            if event["d"] != true {
                                bot.resume = None;
                                let _ = self.save_resume(bot).await;
                            }
                            return End::Reconnect;
                        }
                        Some(0) => {
                            // The sequence moves only after the event is stored,
                            // so a failure here is replayed on reconnect.
                            let Ok(stored) = self.dispatch(bot, &event).await else {
                                return End::Reconnect;
                            };
                            if let (Some(resume), Some(sequence)) = (&mut bot.resume, event["s"].as_i64()) {
                                resume.sequence = sequence;
                            }
                            if stored {
                                let _ = self.save_resume(bot).await;
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    /// Returns whether the event changed anything worth a new resume point.
    async fn dispatch(&self, bot: &mut Bot, event: &Value) -> Result<bool, ApiError> {
        match event["t"].as_str() {
            Some("READY") => {
                let (Some(session), Some(url)) = (
                    event["d"]["session_id"].as_str(),
                    event["d"]["resume_gateway_url"].as_str(),
                ) else {
                    return Err(unavailable());
                };
                bot.resume = Some(Resume {
                    session: session.into(),
                    url: url.into(),
                    sequence: 0,
                });
                self.set_status(bot, "online").await?;
                Ok(true)
            }
            Some("RESUMED") => {
                self.set_status(bot, "online").await?;
                Ok(false)
            }
            Some("MESSAGE_CREATE") => self.admit(&bot.id, &event["d"]).await,
            Some("INTERACTION_CREATE") if bot.shared => self.picked(&bot.id, &event["d"]).await,
            // `unavailable` is an outage; without it the bot was removed.
            Some("GUILD_DELETE") if bot.shared && event["d"]["unavailable"] != true => {
                sqlx::query(
                    "DELETE FROM zuse_rust_discord_servers WHERE guild_id=$1 AND bot_id=$2",
                )
                .bind(event["d"]["id"].as_str().unwrap_or_default())
                .bind(&bot.id)
                .execute(&self.pool)
                .await?;
                Ok(true)
            }
            Some("GUILD_ROLE_DELETE") if bot.shared => {
                let removed = sqlx::query("DELETE FROM zuse_rust_discord_zappers WHERE role_id=$1")
                    .bind(event["d"]["role_id"].as_str().unwrap_or_default())
                    .execute(&self.pool)
                    .await?
                    .rows_affected();
                Ok(removed > 0)
            }
            _ => Ok(false),
        }
    }
    /// Store a message the bot should act on. Replays are ignored.
    pub(super) async fn admit(&self, bot: &str, message: &Value) -> Result<bool, ApiError> {
        let tagged = self.tagged(bot, message).await?;
        let Some(event) = request(message, bot, &tagged) else {
            return Ok(false);
        };
        // With the message content intent every message in every channel the
        // bot sees arrives here, so this stays one primary key lookup.
        let threaded: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM zuse_rust_discord_threads WHERE bot_id=$1 AND channel_id=$2)",
        )
        .bind(bot)
        .bind(&event.channel)
        .fetch_one(&self.pool)
        .await?;
        if !event.addressed && !threaded {
            return Ok(false);
        }
        // A thread opened from a message has that message's id, so a request
        // and the replies in its thread already share a conversation here.
        let conversation = if threaded || event.guild.is_none() {
            event.channel.clone()
        } else {
            event.message.clone()
        };
        if tagged.is_empty() {
            return self.store(bot, &conversation, &event, None).await;
        }
        // One message can ask several Interns; each gets its own request and
        // they share the thread.
        let mut stored = false;
        for (_, target) in &tagged {
            let mut event = event.clone();
            event.id = format!(
                "{}-{}",
                event.message,
                &hash(&format!("{}:{}", target.workspace, target.intern))[..16]
            );
            let own = format!("@{}", target.name);
            if let Some(rest) = event.text.strip_prefix(&own) {
                event.text = rest.trim_start().to_owned();
            }
            stored |= self.store(bot, &conversation, &event, Some(target)).await?;
        }
        Ok(stored)
    }
    async fn store(
        &self,
        bot: &str,
        conversation: &str,
        event: &Event,
        target: Option<&shared::Target>,
    ) -> Result<bool, ApiError> {
        let message = format!("{}-message", command_id(bot, &event.id));
        let stored = sqlx::query("INSERT INTO zuse_rust_discord_jobs(bot_id,event_id,conversation_id,result_message,payload,next_at,created_at,account_id,workspace_id,zapper_id) VALUES($1,$2,$3,$4,$5,$6,$6,$7,$8,$9) ON CONFLICT DO NOTHING")
            .bind(bot).bind(&event.id).bind(conversation).bind(message)
            .bind(self.seal(&job_context(bot, &event.id), event)?).bind(now())
            .bind(target.map(|t| &t.account)).bind(target.map(|t| &t.workspace)).bind(target.map(|t| &t.intern))
            .execute(&self.pool).await?.rows_affected();
        Ok(stored > 0)
    }
}

/// Read a person's message. Bots, webhooks and system messages are skipped,
/// so two bots can never keep each other talking.
pub(super) fn request(
    message: &Value,
    bot: &str,
    tagged: &[(String, shared::Target)],
) -> Option<Event> {
    let author = &message["author"];
    // 0 is a message, 19 a message replying to another.
    if author["bot"] == true
        || author["system"] == true
        || message.get("webhook_id").is_some_and(|id| !id.is_null())
        || !matches!(message["type"].as_i64(), Some(0 | 19))
    {
        return None;
    }
    let guild = message["guild_id"].as_str().map(str::to_owned);
    let mentions = message["mentions"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    let mentioned = mentions.iter().any(|user| user["id"] == bot);
    let mut text = message["content"].as_str().unwrap_or_default().to_owned();
    for user in mentions {
        let Some(id) = user["id"].as_str() else {
            continue;
        };
        let name = if id == bot {
            String::new()
        } else {
            format!("@{}", display_name(user))
        };
        for mark in [format!("<@{id}>"), format!("<@!{id}>")] {
            text = text.replace(&mark, &name);
        }
    }
    for (role, target) in tagged {
        text = text.replace(&format!("<@&{role}>"), &format!("@{}", target.name));
    }
    let text = text.trim().to_owned();
    let has_files = message["attachments"]
        .as_array()
        .is_some_and(|files| !files.is_empty());
    let addressed = mentioned || guild.is_none() || !tagged.is_empty();
    // In a guild thread, don't hijack messages aimed at another person, role,
    // or @everyone/@here, or replies to another person's message.
    if !addressed {
        let other_roles = message["mention_roles"]
            .as_array()
            .is_some_and(|roles| !roles.is_empty());
        let everyone = message["mention_everyone"] == true;
        let reply_to_human = message.get("referenced_message").is_some_and(|r| {
            r.is_object()
                && r["author"]["bot"] != true
                && r.get("webhook_id").is_none_or(Value::is_null)
        });
        if !mentions.is_empty() || other_roles || everyone || reply_to_human {
            return None;
        }
    }
    // Without the message content intent other messages arrive blank.
    if !addressed && text.is_empty() && !has_files {
        return None;
    }
    Some(Event {
        id: message["id"].as_str()?.into(),
        message: message["id"].as_str()?.into(),
        channel: message["channel_id"].as_str()?.into(),
        guild,
        user: author["id"].as_str()?.into(),
        author: message["member"]["nick"]
            .as_str()
            .map_or_else(|| display_name(author), clean_name),
        text,
        addressed,
        has_files,
        reply_channel: None,
        session: None,
        progress_message: None,
        result: None,
        home_channel: None,
        persona: None,
        progress_as_persona: false,
        choices: vec![],
        notice: false,
        sent: 0,
        acknowledged: false,
        succeeded: true,
        asked: None,
        raw_text: None,
        typed_at: 0,
    })
}
pub(super) fn display_name(user: &Value) -> String {
    clean_name(
        user["global_name"]
            .as_str()
            .or(user["username"].as_str())
            .unwrap_or("Discord member"),
    )
}
/// Names share one line with the ids the coordinator reads.
fn clean_name(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(80)
        .collect()
}
fn closed(bot: &mut Bot, frame: Option<&CloseFrame<'_>>) -> End {
    match frame.map(|frame| u16::from(frame.code)) {
        Some(4004) => return End::Refused("token_invalid"),
        // The owner turned an intent off, or the bot needs approval for it.
        Some(4013 | 4014) if bot.content => {
            bot.content = false;
            bot.resume = None;
        }
        Some(4013 | 4014) => return End::Refused("intents_refused"),
        Some(4007 | 4009) => bot.resume = None,
        _ => {}
    }
    End::Reconnect
}
fn heartbeat(bot: &Bot) -> Message {
    let sequence = bot.resume.as_ref().map(|resume| resume.sequence);
    Message::Text(json!({"op": 1, "d": sequence}).to_string())
}
fn introduce(bot: &Bot) -> Message {
    let body = match &bot.resume {
        Some(resume) => {
            json!({"op": 6, "d": {"token": bot.token, "session_id": resume.session, "seq": resume.sequence}})
        }
        None => {
            let content = if bot.content { MESSAGE_CONTENT } else { 0 };
            let guilds = if bot.shared { GUILDS } else { 0 };
            json!({"op": 2, "d": {
                "token": bot.token,
                "intents": GUILD_MESSAGES | DIRECT_MESSAGES | content | guilds,
                "properties": {"os": "linux", "browser": "zuse", "device": "zuse"},
            }})
        }
    };
    Message::Text(body.to_string())
}
/// A random share of one, so bots reconnecting together spread their beats.
fn jitter() -> f64 {
    f64::from(uuid::Uuid::new_v4().as_bytes()[0]) / 255.0
}
/// Two TLS providers are linked into this binary, so rustls has no default.
fn tls() -> Arc<rustls::ClientConfig> {
    static CONFIG: std::sync::OnceLock<Arc<rustls::ClientConfig>> = std::sync::OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let mut roots = rustls::RootCertStore::empty();
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            Arc::new(
                rustls::ClientConfig::builder_with_provider(Arc::new(
                    rustls::crypto::ring::default_provider(),
                ))
                .with_safe_default_protocol_versions()
                .expect("ring supports the default TLS versions")
                .with_root_certificates(roots)
                .with_no_client_auth(),
            )
        })
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

    fn bot(content: bool) -> Bot {
        Bot {
            id: "9".into(),
            generation: "g".into(),
            token: "t".into(),
            content,
            shared: false,
            resume: Some(Resume {
                session: "s".into(),
                url: "wss://resume".into(),
                sequence: 7,
            }),
        }
    }
    fn close(code: u16) -> CloseFrame<'static> {
        CloseFrame {
            code: CloseCode::from(code),
            reason: "".into(),
        }
    }
    #[test]
    fn a_refused_message_content_intent_falls_back_to_mentions() {
        let mut bot = bot(true);
        assert_eq!(closed(&mut bot, Some(&close(4014))), End::Reconnect);
        assert!(!bot.content && bot.resume.is_none());
        assert_eq!(
            closed(&mut bot, Some(&close(4014))),
            End::Refused("intents_refused")
        );
        assert_eq!(
            closed(&mut bot, Some(&close(4004))),
            End::Refused("token_invalid")
        );
    }
    #[test]
    fn ordinary_drops_resume_where_they_left_off() {
        let mut bot = bot(true);
        assert_eq!(closed(&mut bot, Some(&close(1001))), End::Reconnect);
        assert_eq!(closed(&mut bot, None), End::Reconnect);
        let Message::Text(text) = introduce(&bot) else {
            panic!("a text frame")
        };
        let body: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            (body["op"].as_i64(), body["d"]["seq"].as_i64()),
            (Some(6), Some(7))
        );
        closed(&mut bot, Some(&close(4009)));
        let Message::Text(text) = introduce(&bot) else {
            panic!("a text frame")
        };
        let body: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(body["op"], 2);
        assert_eq!(body["d"]["intents"], (1 << 9) | (1 << 12) | (1 << 15));
    }
}
