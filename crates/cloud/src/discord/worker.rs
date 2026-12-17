//! Durable delivery: a stored message to the Zapper's coordinator, and its
//! answer back to where it was asked.
use super::*;
use sqlx::Row;
use zuse_protocol::{
    cloud_task_commands as wire,
    session_commands::SessionCommandPayload,
    slack::{Service, ZapperRequest},
};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// Discord takes 2,000 characters; this leaves room to close a code block.
const MESSAGE_LIMIT: usize = 1_900;
/// Show links without a preview card under every answer.
const SUPPRESS_EMBEDS: i64 = 1 << 2;
/// Standard Unicode reactions, URL-encoded for Discord's reaction endpoints.
const RECEIVED_REACTION: &str = "%F0%9F%91%80"; // 👀
const SUCCEEDED_REACTION: &str = "%E2%9C%85"; // ✅
const FAILED_REACTION: &str = "%E2%9A%A0%EF%B8%8F"; // ⚠️

/// What a step ran into.
pub(super) enum Stop {
    Zuse(ApiError),
    Discord(Refusal),
}
impl From<ApiError> for Stop {
    fn from(error: ApiError) -> Self {
        Self::Zuse(error)
    }
}
impl From<sqlx::Error> for Stop {
    fn from(error: sqlx::Error) -> Self {
        Self::Zuse(error.into())
    }
}
impl From<Refusal> for Stop {
    fn from(refusal: Refusal) -> Self {
        Self::Discord(refusal)
    }
}

/// The bot a job belongs to and the Zapper behind it. The shared bot's jobs
/// start without a Zapper when the message tagged none.
pub(super) struct Link {
    pub(super) bot: String,
    account: String,
    pub(super) workspace: String,
    pub(super) zapper: String,
    pub(super) token: String,
    generation: String,
    shared: bool,
}

impl Discord {
    pub(super) async fn run_worker(&self) {
        loop {
            match self.work_once().await {
                Ok(true) => continue,
                Ok(false) => {}
                Err(error) => tracing::warn!(code = error.code, "Discord delivery deferred"),
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }
    pub(super) async fn save(
        &self,
        bot: &str,
        e: &Event,
        phase: &str,
        delay: i64,
    ) -> Result<(), ApiError> {
        sqlx::query("UPDATE zuse_rust_discord_jobs SET payload=$3,phase=$4,next_at=$5 WHERE bot_id=$1 AND event_id=$2")
            .bind(bot).bind(&e.id).bind(self.seal(&job_context(bot, &e.id), e)?).bind(phase).bind(now() + delay).execute(&self.pool).await?;
        Ok(())
    }
    /// Answer without running anything.
    pub(super) async fn notice(
        &self,
        bot: &str,
        e: &mut Event,
        text: &str,
    ) -> Result<(), ApiError> {
        e.result = Some(text.into());
        e.notice = true;
        self.save(bot, e, "finish", 0).await
    }
    /// Run one due step. Returns whether there was one.
    pub(super) async fn work_once(&self) -> Result<bool, ApiError> {
        let mut lock = self.pool.begin().await?;
        let acquired: bool = sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(hashtextextended(current_schema() || ':zuse-discord-worker',0))")
            .fetch_one(&mut *lock).await?;
        if !acquired {
            return Ok(false);
        }
        let time = now();
        sqlx::query("DELETE FROM zuse_rust_discord_pairings WHERE expires_at<$1")
            .bind(time)
            .execute(&self.pool)
            .await?;
        for table in ["oauth", "pending"] {
            sqlx::query(&format!(
                "DELETE FROM zuse_rust_discord_{table} WHERE expires_at<$1"
            ))
            .bind(time)
            .execute(&self.pool)
            .await?;
        }
        sqlx::query("DELETE FROM zuse_rust_discord_jobs WHERE ctid IN (SELECT ctid FROM zuse_rust_discord_jobs WHERE phase IN ('done','dead','choose') AND created_at<$1 LIMIT 100)")
            .bind(time - 30 * DAY_MS).execute(&self.pool).await?;
        let row = sqlx::query("SELECT j.bot_id,j.event_id,j.result_message,j.payload,j.phase,j.attempts,j.created_at,COALESCE(j.account_id,b.account_id,'') AS account_id,COALESCE(j.workspace_id,b.workspace_id,'') AS workspace_id,COALESCE(j.zapper_id,b.zapper_id,'') AS zapper_id,b.zapper_id IS NULL AS shared,b.credentials,b.generation FROM zuse_rust_discord_jobs j JOIN zuse_rust_discord_bots b USING(bot_id) WHERE j.phase NOT IN ('done','dead','choose') AND j.next_at<=$1 AND b.status IN ('connecting','online') AND NOT EXISTS(SELECT 1 FROM zuse_rust_discord_jobs earlier WHERE earlier.bot_id=j.bot_id AND earlier.conversation_id=j.conversation_id AND earlier.sequence<j.sequence AND earlier.phase IN ('queued','enqueue')) ORDER BY j.next_at,j.sequence LIMIT 1")
            .bind(time).fetch_optional(&self.pool).await?;
        let Some(row) = row else {
            return Ok(false);
        };
        let bot: String = row.get("bot_id");
        let id: String = row.get("event_id");
        let age = time - row.get::<i64, _>("created_at");
        if age > 2 * DAY_MS {
            return self.set_phase(&bot, &id, "dead").await.map(|()| true);
        }
        // Schedule the retry before making any outside request.
        let attempts: i32 = row.get("attempts");
        let delay = (2i64.pow((attempts.clamp(0, 8) + 1) as u32) * 1000).min(300_000);
        sqlx::query("UPDATE zuse_rust_discord_jobs SET attempts=attempts+1,next_at=$3 WHERE bot_id=$1 AND event_id=$2")
            .bind(&bot).bind(&id).bind(time + delay).execute(&self.pool).await?;
        let mut event: Event =
            self.open(&job_context(&bot, &id), &row.get::<String, _>("payload"))?;
        let mut link = Link {
            token: self.open(&bot_context(&bot), &row.get::<String, _>("credentials"))?,
            account: row.get("account_id"),
            workspace: row.get("workspace_id"),
            zapper: row.get("zapper_id"),
            generation: row.get("generation"),
            shared: row.get("shared"),
            bot,
        };
        let phase: String = row.get("phase");
        let message: String = row.get("result_message");
        let outcome = self
            .process(&mut link, &mut event, &phase, &message, age > DAY_MS)
            .await;
        match outcome {
            Ok(()) => {}
            Err(Stop::Discord(refusal)) => {
                self.refused(&link, &id, refusal, time + delay).await?;
            }
            // Asking again would be refused the same way: say so instead.
            Err(Stop::Zuse(error)) if error.status.is_client_error() && !event.notice => {
                tracing::warn!(code = error.code, "Discord request refused");
                let text = crate::slack::refusal_text(error.code);
                self.notice(&link.bot, &mut event, &text).await?;
            }
            Err(Stop::Zuse(error)) => {
                lock.commit().await?;
                return Err(error);
            }
        }
        lock.commit().await?;
        Ok(true)
    }
    pub(super) async fn set_phase(&self, bot: &str, id: &str, phase: &str) -> Result<(), ApiError> {
        sqlx::query("UPDATE zuse_rust_discord_jobs SET phase=$3 WHERE bot_id=$1 AND event_id=$2")
            .bind(bot)
            .bind(id)
            .bind(phase)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    async fn refused(
        &self,
        link: &Link,
        id: &str,
        refusal: Refusal,
        retry_at: i64,
    ) -> Result<(), ApiError> {
        if refusal.status == 401 {
            // Its jobs wait here and continue once the owner pastes a new token.
            sqlx::query(
                "UPDATE zuse_rust_discord_bots SET status='token_invalid' WHERE bot_id=$1 AND generation=$2",
            )
            .bind(&link.bot)
            .bind(&link.generation)
            .execute(&self.pool)
            .await?;
        }
        if refusal.code == Refusal::UNKNOWN_CHANNEL {
            return self.set_phase(&link.bot, id, "dead").await;
        }
        // Missing permissions keep the answer and retry on the same backoff,
        // so inviting the bot again delivers it.
        let next = retry_at.max(now() + refusal.retry_ms.unwrap_or(0));
        sqlx::query("UPDATE zuse_rust_discord_jobs SET next_at=$3 WHERE bot_id=$1 AND event_id=$2")
            .bind(&link.bot)
            .bind(id)
            .bind(next)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    async fn process(
        &self,
        link: &mut Link,
        e: &mut Event,
        phase: &str,
        message: &str,
        expired: bool,
    ) -> Result<(), Stop> {
        if phase == "finish" && e.notice {
            return self.deliver(link, e).await;
        }
        if phase == "ask" {
            self.ask(link, e).await?;
            return Ok(self.save(&link.bot, e, "choose", 0).await?);
        }
        if link.zapper.is_empty() {
            let Some(target) = self.decide(&link.bot, e).await? else {
                return Ok(());
            };
            sqlx::query("UPDATE zuse_rust_discord_jobs SET account_id=$3,workspace_id=$4,zapper_id=$5,payload=$6 WHERE bot_id=$1 AND event_id=$2")
                .bind(&link.bot).bind(&e.id).bind(&target.account).bind(&target.workspace).bind(&target.zapper)
                .bind(self.seal(&job_context(&link.bot, &e.id), e)?).execute(&self.pool).await?;
            link.account = target.account;
            link.workspace = target.workspace;
            link.zapper = target.zapper;
        }
        if phase == "queued"
            && !link.shared
            && e.guild.is_none()
            && let Some(code) = pairing_code(&e.text)
        {
            let reply = self.redeem(link, e, &code).await?;
            return Ok(self.notice(&link.bot, e, reply).await?);
        }
        let actor: Option<String> = sqlx::query_scalar(
            "SELECT actor_id FROM zuse_rust_discord_members WHERE account_id=$1 AND user_id=$2",
        )
        .bind(&link.account)
        .bind(&e.user)
        .fetch_optional(&self.pool)
        .await?;
        let Some(actor) = actor else {
            if !e.addressed {
                // Someone else talking in the thread; they asked for nothing.
                return Ok(self.set_phase(&link.bot, &e.id, "done").await?);
            }
            let text = if link.shared {
                shared::NOT_LINKED
            } else {
                "I only take requests from linked Zuse accounts. In Zuse, open this Zapper's menu → Discord → Link my Discord account, then send me the code in a direct message."
            };
            return Ok(self.notice(&link.bot, e, text).await?);
        };
        // Membership is checked again at every step, including before the
        // answer is posted.
        let access = match crate::access::for_member(
            &self.app,
            &link.account,
            &actor,
            link.account.strip_prefix("organization:"),
            "discord_workspace_access_denied",
        )
        .await
        {
            Ok(access) => access,
            Err(error) if error.status.is_client_error() => {
                return Ok(self
                    .notice(
                        &link.bot,
                        e,
                        "Your Zuse account no longer has access to this Zapper's workspace.",
                    )
                    .await?);
            }
            Err(error) => return Err(error.into()),
        };
        let zapper = match self
            .cloud_zapper(&access, &link.workspace, &link.zapper)
            .await
        {
            Ok(zapper) => zapper,
            Err(error) if error.status.is_client_error() => {
                return Ok(self
                    .notice(
                        &link.bot,
                        e,
                        "Your Zuse account doesn't have access to this Zapper.",
                    )
                    .await?);
            }
            Err(error) => return Err(error.into()),
        };
        if phase == "finish" {
            return self.deliver(link, e).await;
        }
        if expired {
            return Ok(self
                .notice(
                    &link.bot,
                    e,
                    "This is taking longer than a day. Open Zuse to follow it.",
                )
                .await?);
        }
        let runtime = self.app.runtime.as_ref().ok_or_else(unavailable)?;
        // Check billing and team-computer sender admission before creating a
        // Discord thread or queuing work, so refused requests leave no trace.
        if matches!(phase, "queued" | "enqueue") && !e.id.starts_with("report-") {
            match runtime
                .admit_slack_sender(&access, Some(&link.workspace), now())
                .await
            {
                Ok(()) => {}
                Err(error) if error.status.is_client_error() => {
                    e.succeeded = false;
                    return Ok(self
                        .notice(&link.bot, e, &crate::slack::refusal_text(error.code))
                        .await?);
                }
                Err(error) => return Err(error.into()),
            }
        }
        if phase == "queued" {
            if e.has_files {
                return Ok(self
                    .notice(
                        &link.bot,
                        e,
                        "I can't read attachments here yet. Send the request as text.",
                    )
                    .await?);
            }
            if e.text.is_empty() {
                return Ok(self
                    .notice(&link.bot, e, "Mention me with a request.")
                    .await?);
            }
            return self.open_conversation(link, e, &zapper).await;
        }
        let session = e.session.clone().ok_or_else(unavailable)?;
        // A worker report was submitted by the Zapper itself under its own id.
        let command = message.strip_suffix("-message").unwrap_or(message);
        if phase == "enqueue" {
            // If the Zapper is currently waiting on a question in this chat,
            // deliver this thread reply as the answer instead of queuing a new turn.
            if !e.id.starts_with("report-")
                && let Some(head) =
                    crate::slack::read_head(&self.app.store, &access, &link.workspace, &session)
                        .await?
                && let Some(pending) = crate::slack::questions::pending(&head, None)
            {
                let reply = e.raw_text.as_deref().unwrap_or(&e.text);
                let request = wire::Request {
                    command_id: command.to_owned(),
                    session_id: session,
                    wake: wire::WakePolicy::PreserveSleep,
                    action: wire::Action::Submit {
                        message_id: message.to_owned(),
                        payload: SessionCommandPayload::RespondInput {
                            answers: crate::slack::questions::answers(&pending.questions, reply),
                            request_id: pending.request_id,
                        },
                        attachments: vec![],
                        based_on: None,
                    },
                };
                runtime
                    .task_command_submit(&link.workspace, &access, request, now())
                    .await?;
                e.succeeded = true;
                self.finish_reactions(link, e).await;
                return Ok(self.save(&link.bot, e, "done", 0).await?);
            }
            let request = wire::Request {
                command_id: command.to_owned(),
                session_id: session,
                wake: wire::WakePolicy::ExplicitResume,
                action: wire::Action::Queue {
                    queue_id: command.to_owned(),
                    message_id: message.to_owned(),
                    input: wire::Input {
                        run_selection: None,
                        text: e.text.clone(),
                        attachments: vec![],
                        computer_files: vec![],
                        file_refs: vec![],
                        skill_refs: vec![],
                        annotations: vec![],
                        as_goal: false,
                        source: None,
                    },
                    hold_for_turn_end: false,
                },
            };
            runtime
                .task_command_submit(&link.workspace, &access, request, now())
                .await?;
            if !e.acknowledged && e.progress_message.is_none() {
                let (posted, as_persona) = self
                    .post(link, e, "On it. I'll post the answer here.", "progress")
                    .await?;
                e.progress_message = posted["id"].as_str().map(str::to_owned);
                e.progress_as_persona = as_persona;
            }
            return Ok(self.save(&link.bot, e, "poll", 3000).await?);
        }
        let status = runtime
            .task_command_status(&link.workspace, &access, command)
            .await?;
        if matches!(
            status["executionState"].as_str(),
            Some("failed" | "cancelled" | "outcome-unknown")
        ) || matches!(
            status["deliveryState"].as_str(),
            Some("rejected" | "expired" | "cancelled")
        ) {
            e.succeeded = false;
            return Ok(self
                .notice(
                    &link.bot,
                    e,
                    "The request could not finish. Open Zuse to see what happened.",
                )
                .await?);
        }
        if let Some(head) =
            crate::slack::read_head(&self.app.store, &access, &link.workspace, &session).await?
        {
            if let Some((result, succeeded)) = crate::slack::turn_result(&head, message) {
                e.result = Some(result);
                e.succeeded = succeeded;
                return Ok(self.save(&link.bot, e, "finish", 0).await?);
            }
            if let Some(pending) = crate::slack::questions::pending(&head, Some(message))
                && e.asked.as_deref() != Some(pending.request_id.as_str())
            {
                let text = crate::slack::questions::prompt(&pending.questions);
                self.post(link, e, &text, &format!("ask:{}", pending.request_id))
                    .await?;
                e.asked = Some(pending.request_id);
                // The final answer goes below the question, not into an earlier progress reply.
                e.progress_message = None;
            }
        }
        Ok(self.save(&link.bot, e, "poll", 5000).await?)
    }
    /// Link the sender to the Zuse member the code was issued to. A code only
    /// works in a direct message, for the bot it was issued for, once.
    async fn redeem(&self, link: &Link, e: &Event, code: &str) -> Result<&'static str, ApiError> {
        let mut tx = self.pool.begin().await?;
        let actor: Option<String> = sqlx::query_scalar("DELETE FROM zuse_rust_discord_pairings WHERE code_hash=$1 AND bot_id=$2 AND account_id=$3 AND expires_at>$4 RETURNING actor_id")
            .bind(hash(code)).bind(&link.bot).bind(&link.account).bind(now()).fetch_optional(&mut *tx).await?;
        let Some(actor) = actor else {
            return Ok("That code has expired or was already used. Get a new one in Zuse.");
        };
        sqlx::query("DELETE FROM zuse_rust_discord_members WHERE account_id=$1 AND (user_id=$2 OR actor_id=$3)")
            .bind(&link.account).bind(&e.user).bind(&actor).execute(&mut *tx).await?;
        sqlx::query("INSERT INTO zuse_rust_discord_members(account_id,user_id,actor_id,user_name) VALUES($1,$2,$3,$4)")
            .bind(&link.account).bind(&e.user).bind(&actor).bind(&e.author).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok("Linked. Send me a request here, or mention me in a server.")
    }
    /// Decide where the answer goes and write the request the coordinator reads.
    async fn open_conversation(
        &self,
        link: &Link,
        e: &mut Event,
        zapper: &zuse_protocol::zappers::Zapper,
    ) -> Result<(), Stop> {
        if e.raw_text.is_none() {
            e.raw_text = Some(e.text.clone());
        }
        let mut channel_name = None;
        let mut reply_channel = e.channel.clone();
        let mut joined = false;
        if link.shared {
            self.rename_roles(link, zapper).await?;
            e.persona = Some(shared::Persona::of(zapper));
        }
        if e.guild.is_some() {
            let channel = self
                .api(
                    &link.token,
                    Method::GET,
                    &format!("/channels/{}", e.channel),
                    None,
                )
                .await?;
            channel_name = channel["name"].as_str().map(str::to_owned);
            // 10, 11 and 12 are threads already; 0 and 5 can hold new ones.
            let threaded = match channel["type"].as_i64() {
                Some(10..=12) => {
                    e.home_channel = channel["parent_id"].as_str().map(str::to_owned);
                    joined = link.shared;
                    true
                }
                Some(0 | 5) => match self.open_thread(link, e).await {
                    Ok(thread) => {
                        reply_channel = thread;
                        true
                    }
                    // No permission to open threads: answer in the channel.
                    Err(refusal) if refusal.status == 403 => false,
                    Err(refusal) => return Err(refusal.into()),
                },
                _ => false,
            };
            if e.home_channel.is_none() {
                e.home_channel = Some(e.channel.clone());
            }
            if threaded {
                // It already knows the conversation when it spoke here last.
                let last: Option<(Option<String>, Option<String>)> = sqlx::query_as("SELECT workspace_id,zapper_id FROM zuse_rust_discord_threads WHERE bot_id=$1 AND channel_id=$2")
                    .bind(&link.bot).bind(&reply_channel).fetch_optional(&self.pool).await?;
                joined &= last != Some((Some(link.workspace.clone()), Some(link.zapper.clone())));
                self.remember_speaker(link, &reply_channel).await?;
            }
        } else if link.shared {
            self.remember_speaker(link, &reply_channel).await?;
        }
        if joined {
            match self.earlier(link, e).await {
                Ok(earlier) if !earlier.is_empty() => {
                    e.text = format!("{}\n\nEarlier in this thread:\n{earlier}", e.text);
                }
                // Without permission to read history, the request stands alone.
                Ok(_) => {}
                Err(refusal) if refusal.status == 403 => {}
                Err(refusal) => return Err(refusal.into()),
            }
        }
        self.acknowledge(link, e).await;
        e.text = ZapperRequest {
            service: Service::Discord,
            author: &e.author,
            team: e.guild.as_deref().unwrap_or("direct"),
            channel: &e.channel,
            channel_name: channel_name.as_deref(),
            thread: &reply_channel,
            text: &e.text,
            between_people: None,
        }
        .prompt();
        e.reply_channel = Some(reply_channel);
        e.session = Some(zapper.coordinator_chat_id.clone());
        Ok(self.save(&link.bot, e, "enqueue", 0).await?)
    }
    /// Untagged messages in this thread or direct message go to this Zapper.
    async fn remember_speaker(&self, link: &Link, channel: &str) -> Result<(), ApiError> {
        sqlx::query("INSERT INTO zuse_rust_discord_threads(bot_id,channel_id,workspace_id,zapper_id) VALUES($1,$2,$3,$4) ON CONFLICT(bot_id,channel_id) DO UPDATE SET workspace_id=$3,zapper_id=$4")
            .bind(&link.bot).bind(channel)
            .bind(link.shared.then_some(&link.workspace)).bind(link.shared.then_some(&link.zapper))
            .execute(&self.pool).await?;
        Ok(())
    }
    async fn open_thread(&self, link: &Link, e: &Event) -> Result<String, Refusal> {
        let title: String = e
            .text
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(90)
            .collect();
        let opened = self
            .api(
                &link.token,
                Method::POST,
                &format!("/channels/{}/messages/{}/threads", e.channel, e.message),
                Some(json!({"name": title, "auto_archive_duration": 1440})),
            )
            .await;
        match opened {
            Ok(thread) => Ok(thread["id"].as_str().unwrap_or(&e.message).to_owned()),
            // An earlier attempt opened it. A message's thread has its id.
            Err(refusal) if refusal.code == Refusal::THREAD_EXISTS => Ok(e.message.clone()),
            Err(refusal) => Err(refusal),
        }
    }
    /// Returns the message and whether it went out under the Zapper's name.
    async fn post(
        &self,
        link: &Link,
        e: &Event,
        text: &str,
        part: &str,
    ) -> Result<(Value, bool), Stop> {
        if let Some(persona) = &e.persona
            && let Some(posted) = self.post_as(link, e, persona, text).await?
        {
            return Ok((posted, true));
        }
        let channel = e.reply_channel.as_ref().unwrap_or(&e.channel);
        let mut body = message_body(&signed(e, text));
        // Discord drops a repeat of a recent nonce, so a retry after a lost
        // response does not post twice.
        body["nonce"] = json!(&hash(&format!("{}:{part}", e.id))[..24]);
        body["enforce_nonce"] = json!(true);
        if channel == &e.channel && e.guild.is_some() && !e.id.starts_with("report-") {
            body["message_reference"] =
                json!({"message_id": e.message, "fail_if_not_exists": false});
        }
        let posted = self
            .api(
                &link.token,
                Method::POST,
                &format!("/channels/{channel}/messages"),
                Some(body),
            )
            .await?;
        Ok((posted, false))
    }
    /// Post `result`, turning the progress message into its first part.
    async fn deliver(&self, link: &Link, e: &mut Event) -> Result<(), Stop> {
        let result = e.result.clone().unwrap_or_default();
        let result = if result.trim().is_empty() {
            "Done, without a written answer. Open Zuse for details."
        } else {
            &result
        };
        let parts = split(result, MESSAGE_LIMIT);
        while let Some(part) = parts.get(e.sent) {
            let progress = e.progress_message.clone().filter(|_| e.sent == 0);
            let edited = if let Some(id) = progress.as_ref().filter(|_| e.progress_as_persona) {
                self.edit_as(link, e, id, part).await?
            } else if let Some(id) = progress {
                let channel = e.reply_channel.as_ref().unwrap_or(&e.channel);
                match self
                    .api(
                        &link.token,
                        Method::PATCH,
                        &format!("/channels/{channel}/messages/{id}"),
                        Some(message_body(&signed(e, part))),
                    )
                    .await
                {
                    Ok(_) => true,
                    // Someone deleted it: post the answer instead.
                    Err(refusal) if refusal.code == Refusal::UNKNOWN_MESSAGE => false,
                    Err(refusal) => return Err(refusal.into()),
                }
            } else {
                false
            };
            if !edited {
                self.post(link, e, part, &e.sent.to_string()).await?;
            }
            e.sent += 1;
            self.save(&link.bot, e, "finish", 0).await?;
        }
        self.finish_reactions(link, e).await;
        Ok(self.set_phase(&link.bot, &e.id, "done").await?)
    }
    /// Best-effort 👀 reaction on the user's message so we don't spam a
    /// separate progress reply when the bot has Add Reactions permission.
    async fn acknowledge(&self, link: &Link, e: &mut Event) {
        if e.acknowledged || e.id.starts_with("report-") {
            return;
        }
        let path = format!(
            "/channels/{}/messages/{}/reactions/{RECEIVED_REACTION}/@me",
            e.channel, e.message
        );
        if self
            .api(&link.token, Method::PUT, &path, None)
            .await
            .is_ok()
        {
            e.acknowledged = true;
        }
    }
    /// Swap 👀 for ✅ (or ⚠️ on failure/refusal). Best effort.
    async fn finish_reactions(&self, link: &Link, e: &Event) {
        if e.id.starts_with("report-") || !e.acknowledged {
            return;
        }
        let done = if e.succeeded && !e.notice {
            SUCCEEDED_REACTION
        } else {
            FAILED_REACTION
        };
        let add = format!(
            "/channels/{}/messages/{}/reactions/{done}/@me",
            e.channel, e.message
        );
        let remove = format!(
            "/channels/{}/messages/{}/reactions/{RECEIVED_REACTION}/@me",
            e.channel, e.message
        );
        let _ = self.api(&link.token, Method::PUT, &add, None).await;
        let _ = self.api(&link.token, Method::DELETE, &remove, None).await;
    }
}

/// Answers carry text people and agents wrote, so none of it may ping.
pub(super) fn message_body(text: &str) -> Value {
    json!({"content": text, "allowed_mentions": {"parse": []}, "flags": SUPPRESS_EMBEDS})
}
/// Says who is speaking where the bot cannot take the Zapper's name.
fn signed(e: &Event, text: &str) -> String {
    match &e.persona {
        Some(persona) if !e.notice => format!("**{}**\n{text}", persona.name),
        _ => text.to_owned(),
    }
}
fn pairing_code(text: &str) -> Option<String> {
    let code = text.trim().to_uppercase();
    (code.starts_with(http::CODE_PREFIX) && code.len() <= 40 && !code.contains(char::is_whitespace))
        .then_some(code)
}
/// Cut `text` into messages of at most about `limit` characters, at line
/// breaks where it can, reopening a code block that a cut went through.
fn split(text: &str, limit: usize) -> Vec<String> {
    let mut parts = Vec::new();
    let mut rest = text.trim();
    let mut fence: Option<String> = None;
    while !rest.is_empty() {
        let mut part = fence
            .as_ref()
            .map(|open| format!("{open}\n"))
            .unwrap_or_default();
        let room = limit.saturating_sub(part.chars().count()).max(1);
        let cut = match rest.char_indices().nth(room) {
            None => rest.len(),
            Some((end, _)) => rest[..end]
                .rfind('\n')
                .filter(|at| *at >= end / 2)
                .or_else(|| rest[..end].rfind(' ').filter(|at| *at >= end / 2))
                .unwrap_or(end),
        };
        let chunk = &rest[..cut];
        for line in chunk.lines() {
            if let Some(info) = line.trim_start().strip_prefix("```") {
                fence = match fence {
                    Some(_) => None,
                    None if info.contains("```") => None,
                    None => Some(format!("```{}", info.chars().take(20).collect::<String>())),
                };
            }
        }
        part.push_str(chunk.trim_end());
        // Keep the indentation of the line the next part starts with.
        rest = rest[cut..].trim_start_matches('\n');
        if rest.trim().is_empty() {
            rest = "";
        } else if fence.is_some() {
            part.push_str("\n```");
        }
        parts.push(part);
    }
    parts
}

/// Queue the coordinator's answer to a worker report into the conversation
/// whose request created that worker. Runs before the report is deleted, so a
/// crash retries the insert.
pub(crate) async fn queue_worker_reply(
    pool: &PgPool,
    master: &MasterKey,
    child: &str,
    report: &str,
    message: &str,
    now: i64,
) -> Result<(), ApiError> {
    let ready: bool =
        sqlx::query_scalar("SELECT to_regclass('zuse_rust_discord_jobs') IS NOT NULL")
            .fetch_one(pool)
            .await?;
    if !ready {
        return Ok(());
    }
    let rows = sqlx::query("SELECT j.bot_id,j.event_id,j.conversation_id,j.payload,j.account_id,j.workspace_id,j.zapper_id,t.coordinator_chat FROM zuse_rust_zapper_threads t JOIN LATERAL (SELECT message_id FROM zuse_rust_task_command_execution WHERE workspace_id=t.parent_workspace AND session_id=t.coordinator_chat AND message_id IS NOT NULL AND created_at<=t.created_at ORDER BY created_at DESC LIMIT 1) origin ON true JOIN zuse_rust_discord_jobs j ON j.result_message=origin.message_id JOIN zuse_rust_discord_bots b ON b.bot_id=j.bot_id AND COALESCE(j.workspace_id,b.workspace_id)=t.parent_workspace AND COALESCE(j.zapper_id,b.zapper_id)=t.zapper_id WHERE t.child_workspace=$1")
        .bind(child).fetch_all(pool).await?;
    for row in rows {
        let bot: String = row.get("bot_id");
        let mut event: Event = open(
            master,
            &job_context(&bot, &row.get::<String, _>("event_id")),
            &row.get::<String, _>("payload"),
        )?;
        event.id = format!("report-{}", &hash(&format!("{child}:{report}"))[..40]);
        event.session = Some(row.get("coordinator_chat"));
        event.progress_message = None;
        event.result = None;
        event.notice = false;
        event.sent = 0;
        event.acknowledged = false;
        event.succeeded = true;
        event.asked = None;
        event.raw_text = None;
        sqlx::query("INSERT INTO zuse_rust_discord_jobs(bot_id,event_id,conversation_id,result_message,payload,phase,next_at,created_at,account_id,workspace_id,zapper_id) VALUES($1,$2,$3,$4,$5,'poll',$6,$6,$7,$8,$9) ON CONFLICT DO NOTHING")
            .bind(&bot).bind(&event.id).bind(row.get::<String, _>("conversation_id")).bind(message)
            .bind(seal(master, &job_context(&bot, &event.id), &event)?).bind(now)
            .bind(row.get::<Option<String>, _>("account_id")).bind(row.get::<Option<String>, _>("workspace_id")).bind(row.get::<Option<String>, _>("zapper_id")).execute(pool).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_answers_split_at_lines_and_keep_code_blocks_whole() {
        assert_eq!(split("short", 100), ["short"]);
        assert!(split("  \n", 100).is_empty());
        let code = (0..40)
            .map(|n| format!("let value_{n} = {n};"))
            .collect::<Vec<_>>()
            .join("\n");
        let parts = split(&format!("Here:\n```rust\n{code}\n```\nDone."), 200);
        assert!(parts.len() > 2);
        for part in &parts {
            assert!(part.chars().count() <= 204, "{part}");
            assert_eq!(part.matches("```").count() % 2, 0, "{part}");
        }
        assert!(parts[1].starts_with("```rust\n"));
        for n in 0..40 {
            let line = format!("let value_{n} = {n};");
            assert_eq!(parts.iter().filter(|p| p.contains(&line)).count(), 1);
        }
    }
    #[test]
    fn unbroken_text_is_cut_between_characters() {
        let text = "é".repeat(450);
        let parts = split(&text, 100);
        assert_eq!(parts.len(), 5);
        assert_eq!(parts.concat(), text);
    }
    #[test]
    fn only_a_bare_code_is_a_pairing_attempt() {
        assert_eq!(pairing_code(" zuse-ab12 ").as_deref(), Some("ZUSE-AB12"));
        assert!(pairing_code("zuse-ab12 please").is_none());
        assert!(pairing_code("fix the build").is_none());
    }
}
