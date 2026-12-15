use super::*;
use zeroize::Zeroizing;
use zuse_automations::{bounded_text, identifier, slack_text};

/// Re-read the installer's current account connection, including explicit unlink.
pub(super) struct SlackInstall {
    pub team: String,
    pub generation: String,
    pub account: String,
    pub bot_user: String,
    pub bot_token: Zeroizing<String>,
    pub user_token: Zeroizing<String>,
}
impl RuntimeControl {
    pub(super) async fn slack_install(&self, team: &str) -> Result<Option<SlackInstall>, ApiError> {
        let row:Option<Value>=sqlx::query_scalar("SELECT jsonb_build_object('team',i.team_id,'owner',i.owner_id,'generation',i.generation,'sealed',i.sealed,'member',m.sealed,'account',CASE WHEN m.user_id IS NULL THEN i.account_id ELSE m.account_id END) FROM api_slack_installations i LEFT JOIN api_slack_members m ON m.team_id=i.team_id AND m.generation=i.generation AND m.user_id=i.owner_id WHERE i.team_id=$1").bind(team).fetch_optional(&self.pool).await?;
        let Some(row) = row else { return Ok(None) };
        let Some(account) = row["account"].as_str() else {
            return Ok(None);
        };
        let generation = required(&row, "generation")?;
        let credentials: Value = serde_json::from_slice(
            &self
                .master
                .open_api(
                    &format!(
                        "slack-installation\n{}\n{}\n{}",
                        team,
                        required(&row, "owner")?,
                        generation
                    ),
                    required(&row, "sealed")?,
                )
                .map_err(|_| unavailable())?,
        )
        .map_err(|_| unavailable())?;
        let connection = if let Some(member) = row["member"].as_str() {
            let profile: Value = serde_json::from_slice(
                &self
                    .master
                    .open_api(
                        &format!(
                            "slack-member\n{}\n{}\n{}",
                            team,
                            generation,
                            required(&row, "owner")?
                        ),
                        member,
                    )
                    .map_err(|_| unavailable())?,
            )
            .map_err(|_| unavailable())?;
            profile["connection"].clone()
        } else {
            credentials["zuse"].clone()
        };
        if connection["accountId"] != account || connection["organizationId"].is_string() {
            return Ok(None);
        }
        let (Some(bot), Some(user), Some(bot_user)) = (
            credentials["botToken"].as_str(),
            credentials["userToken"].as_str(),
            credentials["botUserId"].as_str(),
        ) else {
            return Ok(None);
        };
        Ok(Some(SlackInstall {
            team: team.into(),
            generation: generation.into(),
            account: account.into(),
            bot_user: bot_user.into(),
            bot_token: Zeroizing::new(bot.into()),
            user_token: Zeroizing::new(user.into()),
        }))
    }
    pub(super) async fn slack_call(
        &self,
        method: &str,
        token: &str,
        body: Value,
    ) -> Result<Value, ApiError> {
        let settings = self.automation_settings()?;
        let mut response = settings
            .http
            .post(settings.slack_origin.join(method).map_err(|_| invalid())?)
            .bearer_auth(token)
            .json(&body)
            .send()
            .await
            .map_err(|_| unavailable())?;
        if !response.status().is_success() {
            return Err(unavailable());
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| unavailable())? {
            if bytes.len() + chunk.len() > 1024 * 1024 {
                return Err(unavailable());
            }
            bytes.extend_from_slice(&chunk)
        }
        let result: Value = serde_json::from_slice(&bytes).map_err(|_| unavailable())?;
        if result["ok"] != true {
            return Err(ApiError::unavailable("slack_request_rejected"));
        }
        Ok(result)
    }
    pub(super) async fn slack_channel(
        &self,
        install: &SlackInstall,
        channel: &str,
    ) -> Result<bool, ApiError> {
        if !identifier(channel, b"CG") {
            return Ok(false);
        }
        let info = self
            .slack_call(
                "conversations.info",
                &install.user_token,
                json!({"channel":channel}),
            )
            .await?;
        Ok(info["channel"]["id"] == channel
            && info["channel"]["is_ext_shared"] != true
            && info["channel"]["is_org_shared"] != true
            && info["channel"]["is_pending_ext_shared"] != true)
    }
    async fn inbox_insert(
        &self,
        owner: &str,
        source: &str,
        event: &str,
        payload: Value,
        time: i64,
    ) -> Result<(), ApiError> {
        if !valid_id(event) {
            return Err(invalid());
        }
        let mut tx = self.pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(format!("automation-owner:{owner}"))
            .execute(&mut *tx)
            .await?;
        let key = self
            .master
            .digest_api(&format!("automation-ingress:{owner}:{source}"), event);
        let exists:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_automation_ingress WHERE account_id=$1 AND source=$2 AND event_key=$3)").bind(owner).bind(source).bind(&key).fetch_one(&mut *tx).await?;
        if !exists {
            let id = uuid::Uuid::new_v4().to_string();
            let sealed = self
                .master
                .seal_api(
                    &format!("rust-automation-ingress:{owner}:{id}"),
                    &payload.to_string(),
                )
                .map_err(|_| unavailable())?;
            // Do not let raw inboxes consume the space needed to normalize them.
            let (records,bytes):(i64,i64)=sqlx::query_as("SELECT COUNT(*),COALESCE(SUM(octet_length(sealed)),0)::bigint FROM zuse_rust_automation_ingress WHERE account_id=$1 AND expires_at>$2").bind(owner).bind(time).fetch_one(&mut *tx).await?;
            if records >= MAX_RECORDS / 4 || bytes + sealed.len() as i64 > MAX_BYTES / 4 {
                return Err(ApiError::conflict("automation_backpressure"));
            }
            capacity(&mut tx, owner, time, sealed.len(), false).await?;
            sqlx::query("INSERT INTO zuse_rust_automation_ingress(id,account_id,source,event_key,sealed,next_attempt_at,created_at,expires_at) VALUES($1,$2,$3,$4,$5,$6,$6,$7) ON CONFLICT DO NOTHING").bind(id).bind(owner).bind(source).bind(key).bind(sealed).bind(time).bind(time+RETENTION).execute(&mut *tx).await?;
            sqlx::query("SELECT pg_notify('zuse_automation_work','ingress')")
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }
    /// The HTTP response is sent after durable inbox acceptance, without provider I/O.
    pub async fn automation_slack_ingress(
        &self,
        timestamp: &str,
        signature: &str,
        body: &[u8],
        time: i64,
    ) -> Result<Value, ApiError> {
        let settings = self.automation_settings()?;
        let secret = settings
            .slack_signing_secret
            .as_deref()
            .ok_or_else(|| ApiError::unavailable("slack_not_configured"))?;
        if body.len() > 256 * 1024
            || !zuse_automations::signatures::slack(secret, timestamp, signature, body, time)
        {
            return Err(ApiError::unauthorized("invalid_slack_signature"));
        }
        let payload: Value = serde_json::from_slice(body).map_err(|_| invalid())?;
        if payload["type"] == "url_verification" {
            let challenge = payload["challenge"]
                .as_str()
                .filter(|c| c.len() <= 2000)
                .ok_or_else(invalid)?;
            return Ok(json!({"challenge":challenge}));
        }
        if payload["type"] != "event_callback"
            || payload["is_ext_shared_channel"] == true
            || payload["event"]["is_ext_shared_channel"] == true
        {
            return Ok(json!({"ok":true}));
        }
        let team = payload["team_id"]
            .as_str()
            .filter(|v| identifier(v, b"T"))
            .ok_or_else(invalid)?;
        let Some(install) = self.slack_install(team).await? else {
            return Ok(json!({"ok":true}));
        };
        let event_id = payload["event_id"].as_str().ok_or_else(invalid)?;
        self.inbox_insert(
            &install.account,
            "slack",
            event_id,
            json!({"payload":payload,"generation":install.generation,"account":install.account}),
            time,
        )
        .await?;
        Ok(json!({"ok":true}))
    }
    pub async fn automation_github_ingress(
        &self,
        event: &str,
        delivery: &str,
        signature: &str,
        body: &[u8],
        time: i64,
    ) -> Result<Value, ApiError> {
        let settings = self.automation_settings()?;
        let secret = settings
            .github_webhook_secret
            .as_deref()
            .ok_or_else(|| ApiError::unavailable("github_webhooks_not_configured"))?;
        if body.len() > 256 * 1024 || !zuse_automations::signatures::github(secret, signature, body)
        {
            return Err(ApiError::unauthorized("invalid_github_signature"));
        }
        if ![
            "push",
            "issues",
            "issue_comment",
            "pull_request",
            "pull_request_review",
            "pull_request_review_comment",
            "check_run",
        ]
        .contains(&event)
        {
            return Ok(json!({"accepted":0}));
        }
        let payload: Value = serde_json::from_slice(body).map_err(|_| invalid())?;
        let installation = payload["installation"]["id"]
            .as_i64()
            .filter(|v| *v > 0)
            .ok_or_else(invalid)?;
        let repo = payload["repository"]["full_name"]
            .as_str()
            .filter(|v| v.len() <= 200)
            .ok_or_else(invalid)?;
        let owners:Vec<(String,Option<Value>)>=sqlx::query_as("SELECT account_id,allowed_repositories FROM api_cloud_github_installations WHERE installation_id=$1 AND suspended=false").bind(installation).fetch_all(&self.pool).await?;
        let mut accepted = 0;
        for (owner, allowed) in owners {
            if repository_allowed(allowed.as_ref(), repo) {
                self.inbox_insert(&owner,"github",delivery,json!({"payload":payload,"event":event,"delivery":delivery,"installation":installation}),time).await?;
                accepted += 1;
            }
        }
        Ok(json!({"accepted":accepted}))
    }
    pub(super) async fn dispatch_owner_event(
        &self,
        owner: &str,
        event: AutomationDispatch,
        time: i64,
    ) -> Result<usize, ApiError> {
        let workspaces:Vec<String>=sqlx::query_scalar("SELECT DISTINCT workspace_id FROM zuse_rust_automation_registrations WHERE account_id=$1 AND enabled ORDER BY workspace_id").bind(owner).fetch_all(&self.pool).await?;
        let mut count = 0;
        for workspace in workspaces {
            let mut tx = self.pool.begin().await?;
            let (row, _, _) = match locked_workspace(&mut tx, &workspace).await {
                Ok(row) => row,
                Err(error)
                    if matches!(
                        error.code,
                        "workspace_runtime_fenced" | "workspace_bootstrap_rejected"
                    ) =>
                {
                    continue;
                }
                Err(error) => return Err(error),
            };
            if row["account_id"] != owner
                || blocked(&row)
                || matches!(row["desired_state"].as_str(), Some("archived" | "deleted"))
            {
                continue;
            }
            let definitions:Vec<(String,String)>=sqlx::query_as("SELECT automation_id,sealed FROM zuse_rust_automation_registrations WHERE workspace_id=$1 AND account_id=$2 AND enabled").bind(&workspace).bind(owner).fetch_all(&mut *tx).await?;
            for (id, sealed) in definitions {
                let r: AutomationRegistration = serde_json::from_slice(
                    &self
                        .master
                        .open_api(&context(&workspace, &id), &sealed)
                        .map_err(|_| unavailable())?,
                )
                .map_err(|_| unavailable())?;
                if zuse_automations::matches_triggers(&r.triggers, &event) {
                    let mut event = event.clone();
                    event.automation_id = id;
                    if self
                        .insert_automation_event(&mut tx, &row, &r, &event, time)
                        .await?
                    {
                        count += 1
                    }
                }
            }
            tx.commit().await?;
        }
        let _ = self.mailbox_changes.send(Arc::from(""));
        Ok(count)
    }
    pub(super) async fn normalize_ingress(
        &self,
        owner: &str,
        source: &str,
        payload: Value,
    ) -> Result<Option<AutomationDispatch>, ApiError> {
        let raw = &payload["payload"];
        if source == "github" {
            let install = payload["installation"].as_i64().ok_or_else(invalid)?;
            let repo = raw["repository"]["full_name"]
                .as_str()
                .ok_or_else(invalid)?;
            let allowed:Option<Option<Value>>=sqlx::query_scalar("SELECT allowed_repositories FROM api_cloud_github_installations WHERE account_id=$1 AND installation_id=$2 AND suspended=false").bind(owner).bind(install).fetch_optional(&self.pool).await?;
            if !allowed.is_some_and(|v| repository_allowed(v.as_ref(), repo)) {
                return Ok(None);
            }
            return Ok(Some(AutomationDispatch {automation_id:String::new(),event_id:required(&payload,"delivery")?.into(),source:"github".into(),prompt:bounded_text(&json!({"issue":raw["issue"],"comment":raw["comment"],"pullRequest":raw["pull_request"],"review":raw["review"],"checkRun":raw["check_run"],"ref":raw["ref"],"commits":raw["commits"]}).to_string(),55_000),context:[("event".into(),required(&payload,"event")?.into()),("repository".into(),repo.into()),("action".into(),raw["action"].as_str().unwrap_or("").into()),("githubInstallationId".into(),install.to_string())].into()}));
        }
        let team = required(raw, "team_id")?;
        let Some(install) = self.slack_install(team).await? else {
            return Ok(None);
        };
        if install.account != owner || payload["generation"] != install.generation {
            return Ok(None);
        }
        let event = &raw["event"];
        if event["user"] == install.bot_user
            || event["subtype"]
                .as_str()
                .is_some_and(|v| !["bot_message", "file_share"].contains(&v))
        {
            return Ok(None);
        }
        let kind = match event["type"].as_str() {
            Some("app_mention") => "mention",
            Some("message") => "message",
            Some("reaction_added") => "reaction",
            _ => return Ok(None),
        };
        if kind == "reaction" && event["item"]["type"] != "message" {
            return Ok(None);
        }
        let channel = if kind == "reaction" {
            event["item"]["channel"].as_str()
        } else {
            event["channel"].as_str()
        }
        .ok_or_else(invalid)?;
        let ts = if kind == "reaction" {
            event["item"]["ts"].as_str()
        } else {
            event["ts"].as_str()
        }
        .filter(|s| {
            !s.is_empty() && s.len() <= 100 && s.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        })
        .ok_or_else(invalid)?;
        if !self.slack_channel(&install, channel).await? {
            return Ok(None);
        }
        let message = if kind == "reaction" {
            let history = self
                .slack_call(
                    "conversations.history",
                    &install.user_token,
                    json!({"channel":channel,"latest":ts,"oldest":ts,"inclusive":true,"limit":1}),
                )
                .await?;
            history["messages"]
                .as_array()
                .and_then(|m| m.first())
                .cloned()
                .filter(|m| m["ts"] == ts)
                .ok_or_else(unavailable)?
        } else {
            event.clone()
        };
        if message["user"] == install.bot_user {
            return Ok(None);
        }
        let mut context: BTreeMap<String, String> = [
            ("event".into(), kind.into()),
            ("channelId".into(), channel.into()),
            ("slackTeamId".into(), team.into()),
            ("slackGeneration".into(), install.generation),
            (
                "slackThreadTs".into(),
                message["thread_ts"].as_str().unwrap_or(ts).into(),
            ),
            ("slackMessageTs".into(), ts.into()),
        ]
        .into();
        if let Some(bot) = message["bot_id"].as_str() {
            context.insert("botId".into(), bot.into());
        }
        if let Some(reaction) = event["reaction"].as_str() {
            context.insert("reaction".into(), bounded_text(reaction, 200));
        }
        Ok(Some(AutomationDispatch {
            automation_id: String::new(),
            event_id: required(raw, "event_id")?.into(),
            source: "slack".into(),
            prompt: bounded_text(&slack_text(&message), 55_000),
            context,
        }))
    }
}
pub(super) fn repository_allowed(allowed: Option<&Value>, repo: &str) -> bool {
    allowed.is_none_or(|v| {
        v.as_array().is_some_and(|a| {
            a.iter()
                .any(|v| v.as_str().is_some_and(|s| s.eq_ignore_ascii_case(repo)))
        })
    })
}
