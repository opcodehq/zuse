use super::ingress::SlackInstall;
use super::*;
impl RuntimeControl {
    pub async fn automation_events(
        &self,
        workspace: &str,
        credential: &str,
        time: i64,
    ) -> Result<Vec<AutomationDelivery>, ApiError> {
        self.automation_settings()?;
        let mut tx = self.pool.begin().await?;
        let (row, _, _) = locked_workspace(&mut tx, workspace).await?;
        super::super::mailbox::runtime_auth(&row, credential, time)?;
        if blocked(&row) || row["desired_state"] == "archived" {
            return Err(ApiError::conflict("cloud_workspace_unavailable"));
        }
        let rows:Vec<(String,i64,String)>=sqlx::query_as("SELECT e.id,e.revision,e.sealed FROM zuse_rust_automation_events e JOIN zuse_rust_automation_registrations r USING(workspace_id,automation_id) WHERE e.workspace_id=$1 AND e.account_id=$2 AND e.state='pending' AND e.expires_at>$3 AND r.enabled AND r.revision=e.revision ORDER BY e.created_at,e.id LIMIT 100").bind(workspace).bind(required(&row,"account_id")?).bind(time).fetch_all(&mut *tx).await?;
        tx.commit().await?;
        let mut events = vec![];
        for (id, revision, sealed) in rows {
            let event: AutomationDispatch = serde_json::from_slice(
                &self
                    .master
                    .open_api(&format!("rust-automation-event:{workspace}:{id}"), &sealed)
                    .map_err(|_| unavailable())?,
            )
            .map_err(|_| unavailable())?;
            if self
                .automation_origin_current(required(&row, "account_id")?, &event)
                .await?
            {
                events.push(AutomationDelivery {
                    id,
                    revision: revision as u64,
                    event,
                });
            } else {
                sqlx::query("UPDATE zuse_rust_automation_events SET state='rejected',error_code='source_disconnected' WHERE workspace_id=$1 AND id=$2 AND state='pending'").bind(workspace).bind(id).execute(&self.pool).await?;
            }
        }
        Ok(events)
    }
    pub async fn automation_ack(
        &self,
        workspace: &str,
        credential: &str,
        id: &str,
        run: Option<&str>,
        rejection: Option<&str>,
        time: i64,
    ) -> Result<Value, ApiError> {
        self.automation_settings()?;
        if !valid_id(id)
            || run.is_some_and(|r| !valid_id(r))
            || run.is_none() == rejection.is_none()
            || rejection.is_some_and(|s| {
                !["definition_changed", "definition_missing", "event_rejected"].contains(&s)
            })
        {
            return Err(invalid());
        }
        let mut tx = self.pool.begin().await?;
        let (row, _, _) = locked_workspace(&mut tx, workspace).await?;
        super::super::mailbox::runtime_auth(&row, credential, time)?;
        let current:Option<(String,Option<String>)>=sqlx::query_as("SELECT state,run_id FROM zuse_rust_automation_events WHERE id=$1 AND workspace_id=$2 AND account_id=$3 AND expires_at>$4 FOR UPDATE").bind(id).bind(workspace).bind(required(&row,"account_id")?).bind(time).fetch_optional(&mut *tx).await?;
        let Some((state, accepted_run)) = current else {
            return Err(ApiError::not_found("automation_event_missing"));
        };
        if state != "pending" {
            if run.is_some() && accepted_run.as_deref() != run {
                return Err(ApiError::conflict("automation_ack_conflict"));
            }
            return Ok(json!({"ok":true}));
        }
        sqlx::query("UPDATE zuse_rust_automation_events SET state=$3,run_id=$4,error_code=$5 WHERE id=$1 AND workspace_id=$2").bind(id).bind(workspace).bind(if rejection.is_some(){"rejected"}else{"admitted"}).bind(run).bind(rejection).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(json!({"ok":true}))
    }
    pub async fn automation_webhook(
        &self,
        workspace: &str,
        id: &str,
        token: &str,
        mut event: AutomationDispatch,
        time: i64,
    ) -> Result<Value, ApiError> {
        self.automation_settings()?;
        if !valid_id(&event.event_id)
            || event.prompt.len() > 60_000
            || serde_json::to_vec(&event.context)
                .map_err(|_| invalid())?
                .len()
                > 60_000
            || !["webhook", "security_scan", "snapshot_build"].contains(&event.source.as_str())
        {
            return Err(invalid());
        }
        let mut tx = self.pool.begin().await?;
        let (row, _, _) = locked_workspace(&mut tx, workspace).await?;
        if blocked(&row) || matches!(row["desired_state"].as_str(), Some("archived" | "deleted")) {
            return Err(ApiError::not_found("automation_hook_missing"));
        }
        let owner = required(&row, "account_id")?;
        let expected = self.master.digest_api(
            &format!("rust-automation-hook:{owner}:{workspace}:{id}"),
            "v1",
        );
        if token.len() != 64 || !equal(&expected, token) {
            return Err(ApiError::unauthorized("invalid_automation_hook"));
        }
        let sealed:Option<String>=sqlx::query_scalar("SELECT sealed FROM zuse_rust_automation_registrations WHERE workspace_id=$1 AND automation_id=$2 AND account_id=$3 AND enabled").bind(workspace).bind(id).bind(owner).fetch_optional(&mut *tx).await?;
        let r: AutomationRegistration = serde_json::from_slice(
            &self
                .master
                .open_api(
                    &context(workspace, id),
                    &sealed.ok_or_else(|| ApiError::not_found("automation_hook_missing"))?,
                )
                .map_err(|_| unavailable())?,
        )
        .map_err(|_| unavailable())?;
        event.automation_id = id.into();
        if !zuse_automations::matches_triggers(&r.triggers, &event) {
            return Err(ApiError::bad_request("automation_trigger_mismatch"));
        }
        let accepted = self
            .insert_automation_event(&mut tx, &row, &r, &event, time)
            .await?;
        tx.commit().await?;
        let _ = self.mailbox_changes.send(Arc::from(workspace));
        Ok(json!({"accepted":accepted}))
    }
    pub async fn automation_result(
        &self,
        workspace: &str,
        credential: &str,
        result: AutomationResult,
        time: i64,
    ) -> Result<Value, ApiError> {
        self.automation_settings()?;
        if !valid_id(&result.id)
            || !valid_id(&result.run_id)
            || !result.status.terminal()
            || result.text.len() > 60_000
        {
            return Err(invalid());
        }
        let mut tx = self.pool.begin().await?;
        let (row, _, _) = locked_workspace(&mut tx, workspace).await?;
        super::super::mailbox::runtime_auth(&row, credential, time)?;
        let event:Option<Value>=sqlx::query_scalar("SELECT to_jsonb(e) FROM zuse_rust_automation_events e WHERE id=$1 AND workspace_id=$2 AND account_id=$3 AND expires_at>$4 FOR UPDATE").bind(&result.id).bind(workspace).bind(required(&row,"account_id")?).bind(time).fetch_optional(&mut *tx).await?;
        let event = event.ok_or_else(|| ApiError::not_found("automation_event_missing"))?;
        if event["run_id"] != result.run_id
            || !matches!(event["state"].as_str(), Some("admitted" | "completed"))
        {
            return Err(ApiError::conflict("automation_result_not_admitted"));
        }
        let digest = self.master.digest_api(
            &format!("automation-result:{workspace}:{}", result.id),
            &serde_json::to_string(&result).map_err(|_| invalid())?,
        );
        if event["state"] == "completed" {
            if event["result_digest"] != digest {
                return Err(ApiError::conflict("automation_result_conflict"));
            }
            return Ok(json!({"ok":true}));
        }
        let payload: AutomationDispatch = serde_json::from_slice(
            &self
                .master
                .open_api(
                    &format!("rust-automation-event:{workspace}:{}", result.id),
                    required(&event, "sealed")?,
                )
                .map_err(|_| unavailable())?,
        )
        .map_err(|_| unavailable())?;
        let automation = required(&event, "automation_id")?;
        if payload.source == "slack" {
            let destination = format!(
                "{}/{}",
                payload.context.get("slackTeamId").ok_or_else(invalid)?,
                payload.context.get("channelId").ok_or_else(invalid)?
            );
            self.queue_outbox(
                &mut tx,
                &row,
                automation,
                &result.run_id,
                "slack-result",
                &destination,
                json!({"event":payload,"text":result.text,"status":result.status}),
                time,
            )
            .await?;
        }
        self.queue_notifications(
            &mut tx,
            &row,
            automation,
            &result.run_id,
            &result.text,
            result.status,
            time,
        )
        .await?;
        sqlx::query("UPDATE zuse_rust_automation_events SET state='completed',result_digest=$3 WHERE workspace_id=$1 AND id=$2").bind(workspace).bind(&result.id).bind(digest).execute(&mut *tx).await?;
        sqlx::query("SELECT pg_notify('zuse_automation_work','outbox')")
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(json!({"ok":true}))
    }
    pub async fn automation_notifications(
        &self,
        workspace: &str,
        credential: &str,
        automation: &str,
        run: &str,
        text: &str,
        status: AutomationRunStatus,
        time: i64,
    ) -> Result<Value, ApiError> {
        self.automation_settings()?;
        if !valid_id(automation) || !valid_id(run) || text.len() > 60_000 || !status.terminal() {
            return Err(invalid());
        }
        let mut tx = self.pool.begin().await?;
        let (row, _, _) = locked_workspace(&mut tx, workspace).await?;
        super::super::mailbox::runtime_auth(&row, credential, time)?;
        self.queue_notifications(&mut tx, &row, automation, run, text, status, time)
            .await?;
        sqlx::query("SELECT pg_notify('zuse_automation_work','outbox')")
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(json!({"ok":true}))
    }
    async fn queue_notifications(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        automation: &str,
        run: &str,
        text: &str,
        status: AutomationRunStatus,
        time: i64,
    ) -> Result<(), ApiError> {
        let workspace = required(row, "workspace_id")?;
        let sealed:Option<String>=sqlx::query_scalar("SELECT sealed FROM zuse_rust_automation_registrations WHERE workspace_id=$1 AND automation_id=$2 AND account_id=$3").bind(workspace).bind(automation).bind(required(row,"account_id")?).fetch_optional(&mut **tx).await?;
        let Some(sealed) = sealed else { return Ok(()) };
        let r: AutomationRegistration = serde_json::from_slice(
            &self
                .master
                .open_api(&context(workspace, automation), &sealed)
                .map_err(|_| unavailable())?,
        )
        .map_err(|_| unavailable())?;
        for n in r.notifications {
            let kind = match n.channel {
                NotificationChannel::Slack => "slack",
                NotificationChannel::Email => "email",
            };
            self.queue_outbox(
                tx,
                row,
                automation,
                run,
                kind,
                &n.destination,
                json!({"text":text,"status":status}),
                time,
            )
            .await?;
        }
        Ok(())
    }
    async fn queue_outbox(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        row: &Value,
        automation: &str,
        run: &str,
        kind: &str,
        destination: &str,
        payload: Value,
        time: i64,
    ) -> Result<(), ApiError> {
        let workspace = required(row, "workspace_id")?;
        let owner = required(row, "account_id")?;
        let id = self.master.digest_api(
            "automation-outbox-v1",
            &json!([workspace, automation, run, kind, destination]).to_string(),
        );
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(format!("automation-owner:{owner}"))
            .execute(&mut **tx)
            .await?;
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM zuse_rust_automation_outbox WHERE id=$1)",
        )
        .bind(&id)
        .fetch_one(&mut **tx)
        .await?;
        if exists {
            return Ok(());
        }
        let sealed = self
            .master
            .seal_api(
                &format!("rust-automation-outbox:{owner}:{id}"),
                &payload.to_string(),
            )
            .map_err(|_| unavailable())?;
        capacity(tx, owner, time, sealed.len(), true).await?;
        sqlx::query("INSERT INTO zuse_rust_automation_outbox(id,workspace_id,automation_id,account_id,run_id,kind,destination,sealed,next_attempt_at,created_at,expires_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$9,$10) ON CONFLICT DO NOTHING").bind(id).bind(workspace).bind(automation).bind(owner).bind(run).bind(kind).bind(destination).bind(sealed).bind(time).bind(time+RETENTION).execute(&mut **tx).await?;
        Ok(())
    }
    pub(super) async fn automation_origin_current(
        &self,
        owner: &str,
        event: &AutomationDispatch,
    ) -> Result<bool, ApiError> {
        if event.source == "slack" {
            let Some(team) = event.context.get("slackTeamId") else {
                return Ok(false);
            };
            let Some(install) = self.slack_install(team).await? else {
                return Ok(false);
            };
            if install.account != owner
                || Some(&install.generation) != event.context.get("slackGeneration")
            {
                return Ok(false);
            }
            let Some(channel) = event.context.get("channelId") else {
                return Ok(false);
            };
            self.slack_channel(&install, channel).await
        } else if event.source == "github" {
            let Some(installation) = event
                .context
                .get("githubInstallationId")
                .and_then(|s| s.parse::<i64>().ok())
            else {
                return Ok(false);
            };
            let allowed:Option<Option<Value>>=sqlx::query_scalar("SELECT allowed_repositories FROM api_cloud_github_installations WHERE account_id=$1 AND installation_id=$2 AND suspended=false").bind(owner).bind(installation).fetch_optional(&self.pool).await?;
            Ok(allowed.is_some_and(|allowed| {
                event
                    .context
                    .get("repository")
                    .is_some_and(|repo| super::ingress::repository_allowed(allowed.as_ref(), repo))
            }))
        } else {
            Ok(true)
        }
    }
    pub(super) async fn deliver_outbox(&self, row: &Value) -> Result<bool, ApiError> {
        let settings = self.automation_settings()?;
        let owner = required(row, "account_id")?;
        let payload: Value = serde_json::from_slice(
            &self
                .master
                .open_api(
                    &format!("rust-automation-outbox:{owner}:{}", required(row, "id")?),
                    required(row, "sealed")?,
                )
                .map_err(|_| unavailable())?,
        )
        .map_err(|_| unavailable())?;
        let workspace = required(row, "workspace_id")?;
        let automation = required(row, "automation_id")?;
        let kind = required(row, "kind")?;
        let destination = required(row, "destination")?;
        let registration:Option<String>=sqlx::query_scalar("SELECT sealed FROM zuse_rust_automation_registrations r JOIN api_cloud_workspaces w USING(workspace_id) JOIN zuse_rust_control_owners o ON o.resource_kind='workspace' AND o.resource_id=w.workspace_id AND o.backend='rust' AND o.generation=COALESCE((w.request_config->>'runtimeGeneration')::bigint,1) WHERE r.workspace_id=$1 AND r.automation_id=$2 AND r.account_id=$3 AND w.account_id=$3 AND w.state NOT IN ('deleted','deleting')").bind(workspace).bind(automation).bind(owner).fetch_optional(&self.pool).await?;
        let Some(registration) = registration else {
            return Ok(false);
        };
        let r: AutomationRegistration = serde_json::from_slice(
            &self
                .master
                .open_api(&context(workspace, automation), &registration)
                .map_err(|_| unavailable())?,
        )
        .map_err(|_| unavailable())?;
        if kind != "slack-result"
            && !r.notifications.iter().any(|n| {
                n.destination == destination
                    && match n.channel {
                        NotificationChannel::Slack => kind == "slack",
                        NotificationChannel::Email => kind == "email",
                    }
            })
        {
            return Ok(false);
        }
        let text = format!(
            "Automation {} · {}\n{}",
            automation,
            payload["status"].as_str().unwrap_or("finished"),
            zuse_automations::bounded_text(payload["text"].as_str().unwrap_or(""), 30_000)
        );
        if kind == "email" {
            let (Some(key), Some(from)) = (&settings.email_api_key, &settings.email_from) else {
                return Err(ApiError::unavailable("automation_email_not_configured"));
            };
            let response=settings.http.post(settings.email_url.clone()).bearer_auth(key.as_str()).header("Idempotency-Key",required(row,"id")?).json(&json!({"from":from,"to":[destination],"subject":"Zuse automation completed","text":text})).send().await.map_err(|_|unavailable())?;
            if !response.status().is_success() {
                return Err(unavailable());
            }
            return Ok(true);
        }
        let (install, channel, thread): (SlackInstall, String, Option<String>) = if kind
            == "slack-result"
        {
            let event: AutomationDispatch =
                serde_json::from_value(payload["event"].clone()).map_err(|_| invalid())?;
            if !self.automation_origin_current(owner, &event).await? {
                return Ok(false);
            }
            let team = event.context.get("slackTeamId").ok_or_else(invalid)?;
            let Some(install) = self.slack_install(team).await? else {
                return Ok(false);
            };
            (
                install,
                event.context.get("channelId").ok_or_else(invalid)?.clone(),
                event.context.get("slackThreadTs").cloned(),
            )
        } else {
            let parts: Vec<_> = destination.split('/').collect();
            let channel = parts.last().copied().ok_or_else(invalid)?.to_owned();
            let teams:Vec<String>=sqlx::query_scalar("SELECT i.team_id FROM api_slack_installations i LEFT JOIN api_slack_members m ON m.team_id=i.team_id AND m.generation=i.generation AND m.user_id=i.owner_id WHERE CASE WHEN m.user_id IS NULL THEN i.account_id ELSE m.account_id END=$1").bind(owner).fetch_all(&self.pool).await?;
            let mut chosen = None;
            for team in teams {
                if parts.len() == 2 && parts[0] != team {
                    continue;
                }
                if let Some(i) = self.slack_install(&team).await?
                    && i.account == owner
                    && self.slack_channel(&i, &channel).await?
                {
                    if chosen.is_some() {
                        return Err(ApiError::conflict("slack_destination_ambiguous"));
                    }
                    chosen = Some(i);
                }
            }
            let Some(install) = chosen else {
                return Ok(false);
            };
            (install, channel, None)
        };
        if !self.slack_channel(&install, &channel).await? {
            return Ok(false);
        }
        let Some(current) = self.slack_install(&install.team).await? else {
            return Ok(false);
        };
        if current.account != owner || current.generation != install.generation {
            return Ok(false);
        }
        // The stable ID is retained across every retry, including an uncertain response.
        let message_id =
            uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_URL, required(row, "id")?.as_bytes())
                .to_string();
        self.slack_call("chat.postMessage",&install.bot_token,json!({"channel":channel,"thread_ts":thread,"text":text,"client_msg_id":message_id,"unfurl_links":false,"unfurl_media":false})).await?;
        Ok(true)
    }
}
