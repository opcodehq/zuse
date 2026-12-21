//! The shared Zuse bot: which servers it is in, which Interns people can tag
//! there, and how one bot answers under several names.
use super::{worker::Link, *};
use sqlx::Row;
use zuse_protocol::interns::{Intern, InternAvatar};

/// The Discord application Zuse runs. Deployments without one still let people
/// bring their own bots.
#[derive(Clone)]
pub struct Config {
    pub(super) token: String,
    pub(super) client_id: String,
    pub(super) client_secret: String,
    /// Ends in `/discord/oauth/callback`.
    pub(super) redirect_uri: String,
}
impl Config {
    const CALLBACK: &str = "/discord/oauth/callback";
    pub fn from_env() -> anyhow::Result<Option<Self>> {
        let get = |key: &str| std::env::var(key).ok().filter(|v| !v.trim().is_empty());
        let values = [
            "DISCORD_BOT_TOKEN",
            "DISCORD_CLIENT_ID",
            "DISCORD_CLIENT_SECRET",
            "ZUSE_DISCORD_REDIRECT_URI",
        ]
        .map(get);
        if values.iter().all(Option::is_none) {
            return Ok(None);
        }
        let [
            Some(token),
            Some(client_id),
            Some(client_secret),
            Some(redirect_uri),
        ] = values
        else {
            anyhow::bail!(
                "The shared Discord bot needs DISCORD_BOT_TOKEN, DISCORD_CLIENT_ID, DISCORD_CLIENT_SECRET and ZUSE_DISCORD_REDIRECT_URI"
            );
        };
        anyhow::ensure!(
            redirect_uri.starts_with("https://") && redirect_uri.ends_with(Self::CALLBACK),
            "ZUSE_DISCORD_REDIRECT_URI must be an HTTPS URL ending in {}",
            Self::CALLBACK
        );
        Ok(Some(Self {
            token,
            client_id,
            client_secret,
            redirect_uri,
        }))
    }
    pub(super) fn public_base(&self) -> &str {
        self.redirect_uri
            .strip_suffix(Self::CALLBACK)
            .unwrap_or(&self.redirect_uri)
    }
}

/// An Intern someone can ask through the shared bot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Target {
    pub(super) account: String,
    pub(super) workspace: String,
    /// Stored under its pre-rename name, which older servers read.
    #[serde(rename = "zapper", alias = "intern")]
    pub(super) intern: String,
    /// What people call it in Discord.
    pub(super) name: String,
}
/// The name and picture an answer is posted with.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Persona {
    pub(super) name: String,
    avatar: InternAvatar,
    /// The Intern's own picture, shown instead of the mascot.
    #[serde(default)]
    picture: Option<String>,
}
impl Persona {
    pub(super) fn of(workspace: &str, intern: &Intern) -> Self {
        Self {
            picture: crate::intern_chat::avatars::picture_path(workspace, intern),
            name: role_name(&intern.config.name),
            avatar: intern.config.avatar.clone().unwrap_or_else(|| {
                zuse_protocol::presentation::intern_mascots::default_avatar(&intern.id)
            }),
        }
    }
}
#[derive(Serialize, Deserialize)]
pub(super) struct Webhook {
    id: String,
    token: String,
}
impl Webhook {
    fn path(&self) -> String {
        format!("/webhooks/{}/{}", self.id, self.token)
    }
}

/// A server member can be called anything, so can an Intern; keep one line and
/// the length Discord allows for both roles and webhook names.
pub(super) fn role_name(name: &str) -> String {
    let name: String = name
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(80)
        .collect();
    let name = name.trim();
    if name.is_empty() {
        "Intern".into()
    } else {
        name.into()
    }
}
/// The Intern `text` starts by naming ("scout, fix it", "@Scout fix it"), and
/// the rest of the text. The longest name wins, so "Scout Two" is not "Scout".
/// Ties are ambiguous and return `None` so the requester gets picker buttons.
pub(super) fn named<'a>(text: &str, targets: &'a [Target]) -> Option<(&'a Target, String)> {
    let said = text.trim_start();
    let said = said.strip_prefix('@').unwrap_or(said);
    let mut best: Option<(&'a Target, String)> = None;
    let mut ambiguous = false;
    for target in targets {
        let mut rest = said.chars();
        let mut matched = true;
        for expected in target.name.chars() {
            if !rest
                .next()
                .is_some_and(|c| c.to_lowercase().eq(expected.to_lowercase()))
            {
                matched = false;
                break;
            }
        }
        if !matched {
            continue;
        }
        let rest = rest.as_str();
        if rest.starts_with(|c: char| c.is_alphanumeric() || c == '_' || c == '-') {
            continue;
        }
        let rest = rest
            .trim_start_matches(|c: char| c.is_whitespace() || ",:".contains(c))
            .to_owned();
        match &best {
            None => {
                best = Some((target, rest));
                ambiguous = false;
            }
            Some((current, _)) if target.name.len() > current.name.len() => {
                best = Some((target, rest));
                ambiguous = false;
            }
            Some((current, _)) if target.name.len() == current.name.len() => {
                ambiguous = true;
            }
            Some(_) => {}
        }
    }
    if ambiguous { None } else { best }
}

impl Discord {
    /// Keep the shared bot's row in step with this deployment's settings.
    pub(super) async fn run_shared(&self) {
        while let Err(error) = self.ensure_shared().await {
            tracing::warn!(code = error.code, "Shared Discord bot is not ready");
            tokio::time::sleep(Duration::from_secs(30)).await;
        }
    }
    pub(super) async fn ensure_shared(&self) -> Result<(), ApiError> {
        let Some(config) = &self.shared else {
            sqlx::query("UPDATE zuse_rust_discord_bots SET status='off' WHERE zapper_id IS NULL")
                .execute(&self.pool)
                .await?;
            return Ok(());
        };
        let user = self
            .api(&config.token, Method::GET, "/users/@me", None)
            .await?;
        let (Some(bot), Some(name)) = (user["id"].as_str(), user["username"].as_str()) else {
            return Err(unavailable());
        };
        let content = self.allow_message_content(&config.token).await?.1;
        let saved = sqlx::query("INSERT INTO zuse_rust_discord_bots(bot_id,application_id,bot_name,credentials,generation,content_intent) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT(bot_id) DO UPDATE SET application_id=$2,bot_name=$3,credentials=$4,generation=$5,content_intent=$6,resume=CASE WHEN zuse_rust_discord_bots.generation=$5 THEN zuse_rust_discord_bots.resume END,status=CASE WHEN zuse_rust_discord_bots.generation=$5 AND zuse_rust_discord_bots.status='online' THEN 'online' ELSE 'connecting' END WHERE zuse_rust_discord_bots.zapper_id IS NULL")
            .bind(bot).bind(&config.client_id).bind(name)
            .bind(self.seal(&bot_context(bot), &config.token)?).bind(hash(&config.token)).bind(content)
            .execute(&self.pool).await?.rows_affected();
        if saved == 0 {
            return Err(ApiError::conflict("discord_bot_already_connected"));
        }
        sqlx::query(
            "UPDATE zuse_rust_discord_bots SET status='off' WHERE zapper_id IS NULL AND bot_id<>$1",
        )
        .bind(bot)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
    pub(super) async fn shared_bot(&self) -> Result<Option<String>, ApiError> {
        if self.shared.is_none() {
            return Ok(None);
        }
        Ok(sqlx::query_scalar("SELECT bot_id FROM zuse_rust_discord_bots WHERE zapper_id IS NULL AND status<>'off' LIMIT 1")
            .fetch_optional(&self.pool).await?)
    }
    /// Let people tag `intern` in a server, as a role with its name.
    pub(super) async fn add_to_server(
        &self,
        account: &str,
        workspace: &str,
        guild: &str,
        intern: &Intern,
    ) -> Result<bool, ApiError> {
        let config = self.shared.as_ref().ok_or_else(unavailable)?;
        // Held until the role is stored, so two clicks cannot make two roles.
        let mut tx = self.pool.begin().await?;
        let known: Option<String> = sqlx::query_scalar("SELECT guild_id FROM zuse_rust_discord_servers WHERE guild_id=$1 AND account_id=$2 FOR UPDATE")
            .bind(guild).bind(account).fetch_optional(&mut *tx).await?;
        if known.is_none() {
            return Err(ApiError::not_found("discord_server_not_connected"));
        }
        let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_discord_zappers WHERE guild_id=$1 AND workspace_id=$2 AND zapper_id=$3)")
            .bind(guild).bind(workspace).bind(&intern.id).fetch_one(&mut *tx).await?;
        if exists {
            return Ok(false);
        }
        let name = role_name(&intern.config.name);
        let role = self
            .api(
                &config.token,
                Method::POST,
                &format!("/guilds/{guild}/roles"),
                Some(json!({"name": name, "mentionable": true, "permissions": "0"})),
            )
            .await
            .map_err(|refusal| match refusal.status {
                403 => ApiError::forbidden("discord_permission_missing"),
                400 => ApiError::conflict("discord_role_refused"),
                _ => refusal.into(),
            })?;
        let role = role["id"].as_str().ok_or_else(unavailable)?;
        sqlx::query("INSERT INTO zuse_rust_discord_zappers(guild_id,workspace_id,zapper_id,role_id,role_name) VALUES($1,$2,$3,$4,$5)")
            .bind(guild).bind(workspace).bind(&intern.id).bind(role).bind(&name).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(true)
    }
    pub(super) async fn remove_from_server(
        &self,
        account: &str,
        workspace: &str,
        guild: &str,
        intern: &str,
    ) -> Result<(), ApiError> {
        let config = self.shared.as_ref().ok_or_else(unavailable)?;
        let role: Option<String> = sqlx::query_scalar("DELETE FROM zuse_rust_discord_zappers z USING zuse_rust_discord_servers s WHERE s.guild_id=z.guild_id AND s.account_id=$1 AND z.guild_id=$2 AND z.workspace_id=$3 AND z.zapper_id=$4 RETURNING z.role_id")
            .bind(account).bind(guild).bind(workspace).bind(intern).fetch_optional(&self.pool).await?;
        // A role left behind only looks untidy; tagging it does nothing now.
        if let Some(role) = role {
            let _ = self
                .api(
                    &config.token,
                    Method::DELETE,
                    &format!("/guilds/{guild}/roles/{role}"),
                    None,
                )
                .await;
        }
        Ok(())
    }
    /// Follow an Intern's new name in every server it is in.
    pub(super) async fn rename_roles(&self, link: &Link, intern: &Intern) -> Result<(), ApiError> {
        let name = role_name(&intern.config.name);
        let rows = sqlx::query("SELECT guild_id,role_id FROM zuse_rust_discord_zappers WHERE workspace_id=$1 AND zapper_id=$2 AND role_name<>$3")
            .bind(&link.workspace).bind(&link.intern).bind(&name).fetch_all(&self.pool).await?;
        for row in rows {
            let (guild, role): (String, String) = (row.get("guild_id"), row.get("role_id"));
            // Stored even when refused: the next rename tries again.
            let _ = self
                .api(
                    &link.token,
                    Method::PATCH,
                    &format!("/guilds/{guild}/roles/{role}"),
                    Some(json!({"name": name})),
                )
                .await;
            sqlx::query("UPDATE zuse_rust_discord_zappers SET role_name=$2 WHERE role_id=$1")
                .bind(role)
                .bind(&name)
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }
    /// The Interns behind the roles a message tags.
    pub(super) async fn tagged(
        &self,
        bot: &str,
        message: &Value,
    ) -> Result<Vec<(String, Target)>, ApiError> {
        let roles: Vec<String> = message["mention_roles"]
            .as_array()
            .map_or(&[][..], Vec::as_slice)
            .iter()
            .filter_map(|role| role.as_str().map(str::to_owned))
            .collect();
        if roles.is_empty() {
            return Ok(vec![]);
        }
        let rows = sqlx::query("SELECT z.role_id,z.workspace_id,z.zapper_id,z.role_name,s.account_id FROM zuse_rust_discord_zappers z JOIN zuse_rust_discord_servers s USING(guild_id) WHERE s.bot_id=$1 AND z.guild_id=$2 AND z.role_id=ANY($3) ORDER BY z.role_id")
            .bind(bot).bind(message["guild_id"].as_str().unwrap_or_default()).bind(&roles).fetch_all(&self.pool).await?;
        Ok(rows
            .iter()
            .map(|row| (row.get("role_id"), target(row)))
            .collect())
    }
    /// Who the sender can ask here: the server's Interns, or in a direct
    /// message those of every server account they are linked to.
    async fn reachable(&self, bot: &str, e: &Event) -> Result<Vec<Target>, ApiError> {
        let rows = sqlx::query("SELECT DISTINCT ON (z.workspace_id,z.zapper_id) z.workspace_id,z.zapper_id,z.role_name,s.account_id FROM zuse_rust_discord_zappers z JOIN zuse_rust_discord_servers s USING(guild_id) JOIN zuse_rust_discord_members m ON m.account_id=s.account_id AND m.user_id=$2 WHERE s.bot_id=$1 AND ($3::text IS NULL OR z.guild_id=$3) ORDER BY z.workspace_id,z.zapper_id")
            .bind(bot).bind(&e.user).bind(&e.guild).fetch_all(&self.pool).await?;
        let mut targets: Vec<Target> = rows.iter().map(target).collect();
        targets.sort_by_key(|target| target.name.to_lowercase());
        Ok(targets)
    }
    /// Find who an untagged request is for. `None` means it was answered or
    /// dropped here instead.
    pub(super) async fn decide(
        &self,
        bot: &str,
        e: &mut Event,
    ) -> Result<Option<Target>, ApiError> {
        let targets = self.reachable(bot, e).await?;
        let last: Option<(String, String)> = sqlx::query_as("SELECT workspace_id,zapper_id FROM zuse_rust_discord_threads WHERE bot_id=$1 AND channel_id=$2 AND zapper_id IS NOT NULL")
            .bind(bot).bind(&e.channel).fetch_optional(&self.pool).await?;
        let last = last.and_then(|(workspace, intern)| {
            targets
                .iter()
                .find(|t| t.workspace == workspace && t.intern == intern)
        });
        let chosen = if let Some((target, rest)) = named(&e.text, &targets) {
            e.text = rest;
            Some(target)
        } else {
            last.or(match targets.as_slice() {
                [only] => Some(only),
                _ => None,
            })
        };
        if let Some(target) = chosen {
            return Ok(Some(target.clone()));
        }
        if !e.addressed {
            self.set_phase(bot, &e.id, "done").await?;
            return Ok(None);
        }
        if targets.is_empty() {
            let linked: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_discord_members m WHERE m.user_id=$1 AND ($2::text IS NULL OR m.account_id=(SELECT account_id FROM zuse_rust_discord_servers WHERE guild_id=$2)))")
                .bind(&e.user).bind(&e.guild).fetch_one(&self.pool).await?;
            let text = if linked {
                "No Intern has been added here yet. In Zuse, open an Intern's menu → Discord and turn on this server."
            } else {
                NOT_LINKED
            };
            self.notice(bot, e, text).await?;
            return Ok(None);
        }
        // Five rows of five buttons; the rest can still be asked by name.
        e.choices = targets.into_iter().take(25).collect();
        self.save(bot, e, "ask", 0).await?;
        Ok(None)
    }
    /// Ask who should take a request, with a button per Intern.
    pub(super) async fn ask(&self, link: &Link, e: &Event) -> Result<(), Refusal> {
        let buttons: Vec<Value> = e
            .choices
            .iter()
            .enumerate()
            .map(|(n, target)| {
                json!({"type": 2, "style": 2, "label": target.name, "custom_id": format!("pick:{}:{n}", e.id)})
            })
            .collect();
        let rows: Vec<Value> = buttons
            .chunks(5)
            .map(|row| json!({"type": 1, "components": row}))
            .collect();
        let mut body = worker::message_body("Who should take this?");
        body["components"] = json!(rows);
        body["nonce"] = json!(&hash(&format!("{}:ask", e.id))[..24]);
        body["enforce_nonce"] = json!(true);
        if e.guild.is_some() {
            body["message_reference"] =
                json!({"message_id": e.message, "fail_if_not_exists": false});
        }
        self.api(
            &link.token,
            Method::POST,
            &format!("/channels/{}/messages", e.channel),
            Some(body),
        )
        .await?;
        Ok(())
    }
    /// Someone pressed one of those buttons.
    pub(super) async fn picked(&self, bot: &str, interaction: &Value) -> Result<bool, ApiError> {
        let pressed = interaction["data"]["custom_id"]
            .as_str()
            .and_then(|id| id.strip_prefix("pick:")?.rsplit_once(':'))
            .and_then(|(event, n)| Some((event, n.parse::<usize>().ok()?)));
        let (Some((id, n)), Some(interaction_id), Some(token)) = (
            pressed,
            interaction["id"].as_str(),
            interaction["token"].as_str(),
        ) else {
            return Ok(false);
        };
        let user = interaction["member"]["user"]["id"]
            .as_str()
            .or(interaction["user"]["id"].as_str())
            .unwrap_or_default();
        let payload: Option<String> = sqlx::query_scalar("SELECT payload FROM zuse_rust_discord_jobs WHERE bot_id=$1 AND event_id=$2 AND phase='choose'")
            .bind(bot).bind(id).fetch_optional(&self.pool).await?;
        let event: Option<Event> = payload
            .map(|payload| self.open(&job_context(bot, id), &payload))
            .transpose()?;
        // 64 shows a note only to whoever pressed; type 7 replaces the question.
        let only_you = |text: &str| json!({"type": 4, "data": {"content": text, "flags": 64}});
        let reply = match event.as_ref().and_then(|e| Some((e, e.choices.get(n)?))) {
            None => only_you("This request was already handed over."),
            Some((event, _)) if event.user != user => {
                only_you("Only the person who asked can choose.")
            }
            Some((event, target)) => {
                let still_enabled = match &event.guild {
                    Some(guild) => {
                        sqlx::query_scalar::<_, bool>(
                            "SELECT EXISTS(SELECT 1 FROM zuse_rust_discord_zappers WHERE guild_id=$1 AND workspace_id=$2 AND zapper_id=$3)",
                        )
                        .bind(guild)
                        .bind(&target.workspace)
                        .bind(&target.intern)
                        .fetch_one(&self.pool)
                        .await?
                    }
                    None => true,
                };
                if !still_enabled {
                    self.set_phase(bot, id, "dead").await?;
                    only_you("That Intern is no longer enabled on this server.")
                } else {
                    sqlx::query("UPDATE zuse_rust_discord_jobs SET account_id=$3,workspace_id=$4,zapper_id=$5,phase='queued',attempts=0,next_at=$6 WHERE bot_id=$1 AND event_id=$2 AND phase='choose'")
                        .bind(bot).bind(id).bind(&target.account).bind(&target.workspace).bind(&target.intern).bind(now())
                        .execute(&self.pool).await?;
                    json!({"type": 7, "data": {"content": format!("{} is on it.", target.name), "components": [], "allowed_mentions": {"parse": []}}})
                }
            }
        };
        // The choice is stored, so a lost reply only leaves the buttons up.
        let _ = self
            .api(
                "",
                Method::POST,
                &format!("/interactions/{interaction_id}/{token}/callback"),
                Some(reply),
            )
            .await;
        Ok(true)
    }
    /// What was said in a thread before `e`, for an Intern joining it.
    pub(super) async fn earlier(&self, link: &Link, e: &Event) -> Result<String, Refusal> {
        const LIMIT: usize = 6_000;
        let messages = self
            .api(
                &link.token,
                Method::GET,
                &format!(
                    "/channels/{}/messages?before={}&limit=50",
                    e.channel, e.message
                ),
                None,
            )
            .await?;
        let mut lines = Vec::new();
        let mut length = 0;
        // Newest first, so a long thread loses its beginning.
        for message in messages.as_array().map_or(&[][..], Vec::as_slice) {
            // 21 stands for the channel message the thread grew from.
            let message = if message["type"] == 21 {
                &message["referenced_message"]
            } else {
                message
            };
            let text = message["content"].as_str().unwrap_or_default().trim();
            if text.is_empty() {
                continue;
            }
            let line = format!("{}: {text}", gateway::display_name(&message["author"]));
            length += line.chars().count();
            if length > LIMIT {
                break;
            }
            lines.push(line);
        }
        lines.reverse();
        Ok(lines.join("\n"))
    }
    /// The channel's webhook, made on first use. `None` when the server does
    /// not let the bot have one.
    async fn webhook(&self, link: &Link, channel: &str) -> Result<Option<Webhook>, worker::Stop> {
        let context = format!("zuse-discord-webhook-v1\n{}\n{channel}", link.bot);
        let stored: Option<String> = sqlx::query_scalar(
            "SELECT credentials FROM zuse_rust_discord_webhooks WHERE bot_id=$1 AND channel_id=$2",
        )
        .bind(&link.bot)
        .bind(channel)
        .fetch_optional(&self.pool)
        .await?;
        if let Some(stored) = stored {
            return Ok(Some(self.open(&context, &stored)?));
        }
        let made = match self
            .api(
                &link.token,
                Method::POST,
                &format!("/channels/{channel}/webhooks"),
                Some(json!({"name": "Zuse"})),
            )
            .await
        {
            Ok(made) => made,
            Err(refusal) if matches!(refusal.status, 400 | 403) => return Ok(None),
            Err(refusal) => return Err(refusal.into()),
        };
        let (Some(id), Some(token)) = (made["id"].as_str(), made["token"].as_str()) else {
            return Ok(None);
        };
        let webhook = Webhook {
            id: id.into(),
            token: token.into(),
        };
        sqlx::query("INSERT INTO zuse_rust_discord_webhooks(bot_id,channel_id,credentials) VALUES($1,$2,$3) ON CONFLICT(bot_id,channel_id) DO UPDATE SET credentials=$3")
            .bind(&link.bot).bind(channel).bind(self.seal(&context, &webhook)?).execute(&self.pool).await?;
        Ok(Some(webhook))
    }
    async fn forget_webhook(&self, link: &Link, channel: &str) -> Result<(), ApiError> {
        sqlx::query("DELETE FROM zuse_rust_discord_webhooks WHERE bot_id=$1 AND channel_id=$2")
            .bind(&link.bot)
            .bind(channel)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
    /// Post under the Intern's name and picture. `None` when the bot has to
    /// post as itself.
    pub(super) async fn post_as(
        &self,
        link: &Link,
        e: &Event,
        persona: &Persona,
        text: &str,
    ) -> Result<Option<Value>, worker::Stop> {
        let (Some(home), Some(config)) = (&e.home_channel, &self.shared) else {
            return Ok(None);
        };
        let mut body = worker::message_body(text);
        body["username"] = json!(persona.name);
        body["avatar_url"] = json!(match &persona.picture {
            Some(picture) => format!("{}/discord/pictures/{picture}", config.public_base()),
            None => format!(
                "{}/discord/avatars/{}/{}.png?v=3",
                config.public_base(),
                persona.avatar.mascot,
                persona.avatar.color
            ),
        });
        for _ in 0..2 {
            let Some(webhook) = self.webhook(link, home).await? else {
                return Ok(None);
            };
            let path = format!("{}?wait=true{}", webhook.path(), thread_query(e, "&"));
            match self.api("", Method::POST, &path, Some(body.clone())).await {
                Ok(posted) => return Ok(Some(posted)),
                // Someone deleted it in the server's settings: make another.
                Err(refusal) if refusal.webhook_gone() => self.forget_webhook(link, home).await?,
                // For example a name Discord does not allow on webhooks.
                Err(refusal) if refusal.status == 400 => return Ok(None),
                Err(refusal) => return Err(refusal.into()),
            }
        }
        Ok(None)
    }
    /// Returns whether the message was still there to change.
    pub(super) async fn edit_as(
        &self,
        link: &Link,
        e: &Event,
        id: &str,
        text: &str,
    ) -> Result<bool, worker::Stop> {
        let Some(home) = &e.home_channel else {
            return Ok(false);
        };
        let Some(webhook) = self.webhook(link, home).await? else {
            return Ok(false);
        };
        let path = format!("{}/messages/{id}{}", webhook.path(), thread_query(e, "?"));
        match self
            .api("", Method::PATCH, &path, Some(worker::message_body(text)))
            .await
        {
            Ok(_) => Ok(true),
            Err(refusal) if refusal.webhook_gone() => {
                self.forget_webhook(link, home).await?;
                Ok(false)
            }
            Err(refusal) if refusal.code == Refusal::UNKNOWN_MESSAGE => Ok(false),
            Err(refusal) => Err(refusal.into()),
        }
    }
}
/// A webhook belongs to a channel; a thread in it has to be named.
fn thread_query(e: &Event, mark: &str) -> String {
    e.reply_channel
        .as_ref()
        .filter(|thread| Some(*thread) != e.home_channel.as_ref())
        .map(|thread| format!("{mark}thread_id={thread}"))
        .unwrap_or_default()
}
fn target(row: &sqlx::postgres::PgRow) -> Target {
    Target {
        account: row.get("account_id"),
        workspace: row.get("workspace_id"),
        intern: row.get("zapper_id"),
        name: row.get("role_name"),
    }
}
pub(super) const NOT_LINKED: &str = "I only take requests from linked Zuse accounts. In Zuse, open an Intern's menu → Discord and connect your Discord account.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_can_start_with_a_interns_name() {
        let targets = ["Scout", "Scout Two", "Élan"].map(|name| Target {
            account: "a".into(),
            workspace: "w".into(),
            intern: name.into(),
            name: name.into(),
        });
        let who = |text: &str| named(text, &targets).map(|(t, rest)| (t.name.as_str(), rest));
        assert_eq!(who("scout fix it"), Some(("Scout", "fix it".into())));
        assert_eq!(who(" @SCOUT: fix it"), Some(("Scout", "fix it".into())));
        assert_eq!(who("scout two, go"), Some(("Scout Two", "go".into())));
        assert_eq!(who("élan hi"), Some(("Élan", "hi".into())));
        assert_eq!(who("scout"), Some(("Scout", String::new())));
        assert_eq!(who("scouting report"), None);
        assert_eq!(who("ask scout"), None);
        let duplicate = [targets[0].clone(), targets[0].clone()];
        assert_eq!(named("scout fix it", &duplicate), None);
    }
}
