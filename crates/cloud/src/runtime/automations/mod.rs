//! Authenticated automation registration, durable delivery and retained-runtime wakes.
//! No provider effect runs inside event admission. All contents use the account vault.
use super::*;
use std::collections::BTreeMap;
use zuse_protocol::automation::*;
mod delivery;
mod ingress;
#[cfg(test)]
mod tests;
mod worker;
pub(crate) use worker::automation_workspace;
pub(crate) mod workspace;
pub const MIGRATION: &str = include_str!("../../../migrations/0062_automations.sql");
pub const RETENTION: i64 = 7 * 24 * 60 * 60 * 1000;
const MAX_RECORDS: i64 = 2000;
const MAX_BYTES: i64 = 8 * 1024 * 1024;
/// Secret-bearing settings deliberately have no Debug/Serialize implementation.
pub struct Settings {
    pub public_origin: String,
    pub slack_signing_secret: Option<zeroize::Zeroizing<String>>,
    pub github_webhook_secret: Option<zeroize::Zeroizing<String>>,
    pub email_api_key: Option<zeroize::Zeroizing<String>>,
    pub email_from: Option<String>,
    pub slack_connect_url: Option<String>,
    pub(crate) http: reqwest::Client,
    pub(crate) slack_origin: reqwest::Url,
    pub(crate) email_url: reqwest::Url,
}
impl Settings {
    pub fn from_env() -> anyhow::Result<Option<Self>> {
        if std::env::var("ZUSE_AUTOMATIONS_ENABLED").as_deref() != Ok("true") {
            return Ok(None);
        }
        let origin =
            std::env::var("API_ISSUER").unwrap_or_else(|_| "https://api-rust.zuse.sh".into());
        let url = reqwest::Url::parse(&origin)?;
        let secure = url.scheme() == "https";
        #[cfg(feature = "local-acceptance")]
        let secure = secure || crate::local_acceptance::loopback_http(&url);
        anyhow::ensure!(
            secure && url.origin().ascii_serialization() == origin.trim_end_matches('/'),
            "Automation origin must be an HTTPS origin"
        );
        let secret = |key: &str| {
            std::env::var(key)
                .ok()
                .filter(|s| !s.is_empty())
                .map(zeroize::Zeroizing::new)
        };
        let connect = std::env::var("ZUSE_AUTOMATION_SLACK_CONNECT_URL").ok();
        if let Some(v) = &connect {
            let u = reqwest::Url::parse(v)?;
            anyhow::ensure!(
                u.scheme() == "https" && u.username().is_empty() && u.password().is_none(),
                "Invalid Slack connection URL"
            )
        }
        Ok(Some(Self {
            public_origin: origin.trim_end_matches('/').into(),
            slack_signing_secret: secret("SLACK_SIGNING_SECRET"),
            github_webhook_secret: secret("GITHUB_WEBHOOK_SECRET"),
            email_api_key: secret("ZUSE_AUTOMATION_EMAIL_API_KEY"),
            email_from: std::env::var("ZUSE_AUTOMATION_EMAIL_FROM").ok(),
            slack_connect_url: connect,
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(15))
                .build()?,
            slack_origin: "https://slack.com/api/".parse()?,
            email_url: "https://api.resend.com/emails".parse()?,
        }))
    }
}
fn invalid() -> ApiError {
    ApiError::bad_request("invalid_automation_request")
}
fn unavailable() -> ApiError {
    ApiError::unavailable("automation_delivery_unavailable")
}
fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
fn context(workspace: &str, id: &str) -> String {
    format!("rust-automation-registration:{workspace}:{id}")
}
fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 200 && !id.chars().any(char::is_control)
}
/// Serialize admissions and reserve one quarter of the owner budget for results.
async fn capacity(
    tx: &mut Transaction<'_, Postgres>,
    owner: &str,
    time: i64,
    bytes: usize,
    result: bool,
) -> Result<(), ApiError> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
        .bind(format!("automation-owner:{owner}"))
        .execute(&mut **tx)
        .await?;
    let (count,size):(i64,i64)=sqlx::query_as("SELECT COUNT(*),COALESCE(SUM(octet_length(sealed)),0)::bigint FROM (SELECT sealed FROM zuse_rust_automation_events WHERE account_id=$1 AND expires_at>$2 UNION ALL SELECT sealed FROM zuse_rust_automation_ingress WHERE account_id=$1 AND expires_at>$2 UNION ALL SELECT sealed FROM zuse_rust_automation_outbox WHERE account_id=$1 AND expires_at>$2) retained").bind(owner).bind(time).fetch_one(&mut **tx).await?;
    let (records, limit) = if result {
        (MAX_RECORDS, MAX_BYTES)
    } else {
        (MAX_RECORDS * 3 / 4, MAX_BYTES * 3 / 4)
    };
    if count >= records || size + bytes as i64 > limit {
        return Err(ApiError::conflict("automation_backpressure"));
    }
    Ok(())
}
struct NewEvent<'a> {
    id: String,
    workspace: &'a str,
    automation: &'a str,
    owner: &'a str,
    revision: i64,
    key: String,
    payload: String,
    digest: Option<String>,
}

impl RuntimeControl {
    pub fn with_automations(mut self, settings: Settings) -> Self {
        self.automations = Some(Arc::new(settings));
        self
    }
    fn automation_settings(&self) -> Result<&Settings, ApiError> {
        self.automations
            .as_deref()
            .ok_or_else(|| ApiError::unavailable("automations_disabled"))
    }
    pub async fn automation_ready(&self) -> Result<(), ApiError> {
        let ready:bool=sqlx::query_scalar("SELECT to_regclass('zuse_rust_automation_registrations') IS NOT NULL AND to_regclass('zuse_rust_automation_events') IS NOT NULL AND to_regclass('zuse_rust_automation_outbox') IS NOT NULL AND to_regclass('zuse_rust_automation_ingress') IS NOT NULL AND to_regclass('zuse_rust_automation_launch_cancellations') IS NOT NULL").fetch_one(&self.pool).await?;
        if !ready {
            return Err(ApiError::unavailable("automation_schema_not_ready"));
        }
        Ok(())
    }
    pub async fn automation_register(
        &self,
        id: &str,
        credential: &str,
        input: AutomationSnapshot,
        time: i64,
    ) -> Result<Value, ApiError> {
        let settings = self.automation_settings()?;
        if input.definitions.len() > 100 {
            return Err(invalid());
        }
        let mut tx = self.pool.begin().await?;
        let (workspace, _, _) = locked_workspace(&mut tx, id).await?;
        super::mailbox::runtime_auth(&workspace, credential, time)?;
        if blocked(&workspace) || workspace["desired_state"] == "archived" {
            return Err(ApiError::conflict("cloud_workspace_unavailable"));
        }
        let owner = required(&workspace, "account_id")?;
        let mut ids = std::collections::HashSet::new();
        let mut hooks = vec![];
        for r in input.definitions {
            if !valid_id(&r.id)
                || matches!(r.id.as_str(), "." | "..")
                || !r
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_:.".contains(&b))
                || !ids.insert(r.id.clone())
                || r.revision == 0
                || r.revision > i64::MAX as u64
                || r.triggers.is_empty()
                || r.triggers.len() > 20
                || r.notifications.len() > 20
            {
                return Err(invalid());
            }
            zuse_automations::validate_triggers(&r.triggers).map_err(|_| invalid())?;
            for n in &r.notifications {
                zuse_automations::validate_notification(n).map_err(|_| invalid())?;
            }
            let prior:Option<(String,i64,bool,Value)>=sqlx::query_as("SELECT sealed,revision,enabled,cursors FROM zuse_rust_automation_registrations WHERE workspace_id=$1 AND automation_id=$2 FOR UPDATE").bind(id).bind(&r.id).fetch_optional(&mut *tx).await?;
            let cursors = if let Some((sealed, revision, enabled, cursors)) = &prior {
                if *revision > r.revision as i64 {
                    return Err(ApiError::conflict("automation_revision_stale"));
                }
                let previous: AutomationRegistration = serde_json::from_slice(
                    &self
                        .master
                        .open_api(&context(id, &r.id), sealed)
                        .map_err(|_| unavailable())?,
                )
                .map_err(|_| unavailable())?;
                if *revision == r.revision as i64
                    && (previous.triggers != r.triggers
                        || previous.notifications != r.notifications
                        || *enabled != r.enabled)
                {
                    return Err(ApiError::conflict("automation_revision_reused"));
                }
                if previous.triggers == r.triggers && *enabled == r.enabled {
                    serde_json::from_value::<Vec<Option<i64>>>(cursors.clone())
                        .map_err(|_| unavailable())?
                } else {
                    r.triggers
                        .iter()
                        .map(|t| zuse_automations::schedule::next(t, time).map_err(|_| invalid()))
                        .collect::<Result<Vec<_>, _>>()?
                }
            } else {
                r.triggers
                    .iter()
                    .map(|t| zuse_automations::schedule::next(t, time).map_err(|_| invalid()))
                    .collect::<Result<Vec<_>, _>>()?
            };
            let next = cursors.iter().flatten().min().copied();
            let sealed = self
                .master
                .seal_api(
                    &context(id, &r.id),
                    &serde_json::to_string(&r).map_err(|_| invalid())?,
                )
                .map_err(|_| unavailable())?;
            sqlx::query("INSERT INTO zuse_rust_automation_registrations(workspace_id,automation_id,account_id,revision,enabled,sealed,cursors,next_run_at,updated_at) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9) ON CONFLICT(workspace_id,automation_id) DO UPDATE SET account_id=EXCLUDED.account_id,revision=EXCLUDED.revision,enabled=EXCLUDED.enabled,sealed=EXCLUDED.sealed,cursors=EXCLUDED.cursors,next_run_at=EXCLUDED.next_run_at,updated_at=EXCLUDED.updated_at")
                .bind(id).bind(&r.id).bind(owner).bind(r.revision as i64).bind(r.enabled).bind(sealed).bind(serde_json::to_value(cursors).map_err(|_|invalid())?).bind(next).bind(time).execute(&mut *tx).await?;
            if r.triggers.iter().any(|t| {
                matches!(
                    t,
                    AutomationTrigger::Webhook {}
                        | AutomationTrigger::SecurityScan {}
                        | AutomationTrigger::SnapshotBuild {}
                )
            }) {
                hooks.push(AutomationHook {
                    automation_id: r.id.clone(),
                    url: format!(
                        "{}/v1/cloud/automation-hooks/{}/{}",
                        settings.public_origin, id, r.id
                    ),
                    token: self
                        .master
                        .digest_api(&format!("rust-automation-hook:{owner}:{id}:{}", r.id), "v1"),
                });
            }
        }
        let ids: Vec<_> = ids.into_iter().collect();
        sqlx::query("DELETE FROM zuse_rust_automation_registrations WHERE workspace_id=$1 AND NOT(automation_id=ANY($2))").bind(id).bind(&ids).execute(&mut *tx).await?;
        sqlx::query("UPDATE zuse_rust_automation_events e SET state='rejected',error_code='definition_changed' WHERE workspace_id=$1 AND state='pending' AND NOT EXISTS(SELECT 1 FROM zuse_rust_automation_registrations r WHERE r.workspace_id=e.workspace_id AND r.automation_id=e.automation_id AND r.revision=e.revision AND r.enabled)").bind(id).execute(&mut *tx).await?;
        sqlx::query("SELECT pg_notify('zuse_automation_work',$1)")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        let teams: Vec<String> = if sqlx::query_scalar::<_,bool>("SELECT to_regclass('api_slack_installations') IS NOT NULL AND to_regclass('api_slack_members') IS NOT NULL").fetch_one(&self.pool).await? {
            sqlx::query_scalar("SELECT i.team_id FROM api_slack_installations i LEFT JOIN api_slack_members m ON m.team_id=i.team_id AND m.generation=i.generation AND m.user_id=i.owner_id WHERE CASE WHEN m.user_id IS NULL THEN i.account_id ELSE m.account_id END=$1 ORDER BY i.team_id").bind(owner).fetch_all(&self.pool).await?
        } else { vec![] };
        let mut slack_teams = vec![];
        for team in teams {
            if self
                .slack_install(&team)
                .await?
                .is_some_and(|i| i.account == owner)
            {
                slack_teams.push(json!({"id":team}));
            }
        }
        let email = settings.email_api_key.is_some() && settings.email_from.is_some();
        let _ = self.mailbox_changes.send(Arc::from(id));
        Ok(
            json!({"hooks":hooks,"emailNotifications":email,"slackNotifications":settings.slack_signing_secret.is_some(),"integrations":{"slackConfigured":settings.slack_signing_secret.is_some(),"githubConfigured":settings.github_webhook_secret.is_some(),"emailConfigured":email,"slackConnectUrl":settings.slack_connect_url,"slackTeams":slack_teams}}),
        )
    }
    async fn insert_automation_event(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        workspace: &Value,
        registration: &AutomationRegistration,
        event: &AutomationDispatch,
        time: i64,
    ) -> Result<bool, ApiError> {
        zuse_automations::validate_event(event).map_err(|_| invalid())?;
        let id = required(workspace, "workspace_id")?;
        let owner = required(workspace, "account_id")?;
        let key = self.master.digest_api(
            &format!("rust-automation-event:{id}:{}", registration.id),
            &serde_json::to_string(&(event.source.as_str(), event.event_id.as_str()))
                .map_err(|_| invalid())?,
        );
        let (_, inserted) = self
            .record_event(
                tx,
                NewEvent {
                    id: uuid::Uuid::new_v4().to_string(),
                    workspace: id,
                    automation: &registration.id,
                    owner,
                    revision: registration.revision as i64,
                    key,
                    payload: serde_json::to_string(event).map_err(|_| invalid())?,
                    digest: None,
                },
                time,
            )
            .await?;
        Ok(inserted)
    }

    async fn record_event(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        event: NewEvent<'_>,
        time: i64,
    ) -> Result<(String, bool), ApiError> {
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(format!("automation-owner:{}", event.owner))
            .execute(&mut **tx)
            .await?;
        let existing: Option<(String, Option<String>)> = sqlx::query_as(
            "SELECT id,result_digest FROM zuse_rust_automation_events
             WHERE workspace_id=$1 AND automation_id=$2 AND event_key=$3",
        )
        .bind(event.workspace)
        .bind(event.automation)
        .bind(&event.key)
        .fetch_optional(&mut **tx)
        .await?;
        if let Some((id, digest)) = existing {
            if event.digest.is_some() && event.digest != digest {
                return Err(ApiError::conflict("automation_event_fingerprint_mismatch"));
            }
            return Ok((id, false));
        }
        let sealed = self
            .master
            .seal_api(
                &format!("rust-automation-event:{}:{}", event.workspace, event.id),
                &event.payload,
            )
            .map_err(|_| unavailable())?;
        capacity(tx, event.owner, time, sealed.len(), false).await?;
        sqlx::query("INSERT INTO zuse_rust_automation_events(id,workspace_id,automation_id,account_id,revision,event_key,
                sealed,state,result_digest,created_at,expires_at,next_attempt_at)
            VALUES($1,$2,$3,$4,$5,$6,$7,'pending',$8,$9,$10,$9)")
            .bind(&event.id).bind(event.workspace).bind(event.automation).bind(event.owner).bind(event.revision)
            .bind(event.key).bind(sealed).bind(event.digest).bind(time).bind(time+RETENTION)
            .execute(&mut **tx).await?;
        sqlx::query("SELECT pg_notify('zuse_automation_work',$1)")
            .bind(event.workspace)
            .execute(&mut **tx)
            .await?;
        Ok((event.id, true))
    }
}

impl RuntimeControl {
    /// Creation and cancellation share the cloud-create owner lock. This authority
    /// is permanent: engine recovery can replay an uncertain launch long afterward.
    pub(super) async fn automation_launch_fence(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        owner: &str,
        key: &str,
    ) -> Result<(), ApiError> {
        if self.automations.is_none() {
            return Err(ApiError::conflict("automations_disabled"));
        }
        let cancelled:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_automation_launch_cancellations WHERE account_id=$1 AND launch_key=$2)").bind(owner).bind(key).fetch_one(&mut **tx).await?;
        if cancelled {
            return Err(ApiError::conflict("automation_launch_cancelled"));
        }
        Ok(())
    }
    pub async fn automation_cancel_launch(
        &self,
        access: &crate::access::Access,
        run: &str,
        time: i64,
    ) -> Result<Value, ApiError> {
        if access.membership.is_some()
            || access.owner_id != access.actor.account_id
            || !valid_id(run)
        {
            return Err(ApiError::forbidden("workspace_access_denied"));
        }
        self.automation_settings()?;
        let key = format!("automation:{run}");
        let owner = &access.owner_id;
        let mut tx = self.pool.begin().await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1,0))")
            .bind(format!("cloud-create:{owner}"))
            .execute(&mut *tx)
            .await?;
        let (count, duplicate):(i64,bool)=sqlx::query_as("SELECT COUNT(*) FILTER(WHERE state='pending'),COALESCE(BOOL_OR(launch_key=$2),false) FROM zuse_rust_automation_launch_cancellations WHERE account_id=$1").bind(owner).bind(&key).fetch_one(&mut *tx).await?;
        if count >= MAX_RECORDS && !duplicate {
            return Err(ApiError::conflict("automation_backpressure"));
        }
        let exists:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM api_cloud_workspaces WHERE account_id=$1 AND idempotency_key=$2 AND state NOT IN ('deleted','deleting'))").bind(owner).bind(&key).fetch_one(&mut *tx).await?;
        sqlx::query("INSERT INTO zuse_rust_automation_launch_cancellations(account_id,launch_key,run_id,state,next_attempt_at,created_at,expires_at) VALUES($1,$2,$3,$4,$5,$5,$6) ON CONFLICT(account_id,launch_key) DO NOTHING").bind(owner).bind(&key).bind(run).bind(if exists{"pending"}else{"completed"}).bind(time).bind(time+RETENTION).execute(&mut *tx).await?;
        sqlx::query("SELECT pg_notify('zuse_automation_work','cancel-launch')")
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        let done = if exists {
            self.advance_launch_cancellation(owner, &key, run, time)
                .await?
        } else {
            true
        };
        Ok(json!({"done":done}))
    }
    pub(super) async fn advance_launch_cancellation(
        &self,
        owner: &str,
        key: &str,
        run: &str,
        time: i64,
    ) -> Result<bool, ApiError> {
        let workspace:Option<String>=sqlx::query_scalar("SELECT workspace_id FROM api_cloud_workspaces WHERE account_id=$1 AND idempotency_key=$2 AND state NOT IN ('deleted','deleting')").bind(owner).bind(key).fetch_optional(&self.pool).await?;
        let done = if let Some(id) = workspace {
            let access = crate::access::Access {
                actor: crate::auth::Principal {
                    account_id: owner.into(),
                },
                scope: crate::access::Scope::Personal,
                owner_id: owner.into(),
                membership: None,
            };
            self.lifecycle_action(
                &id,
                &access,
                zuse_protocol::cloud_lifecycle::Action::Pause,
                Some(&format!("automation-cancel:{run}")),
                time,
            )
            .await
            .is_ok()
        } else {
            true
        };
        sqlx::query("UPDATE zuse_rust_automation_launch_cancellations SET state=$3,attempts=attempts+1,next_attempt_at=$4 WHERE account_id=$1 AND launch_key=$2").bind(owner).bind(key).bind(if done{"completed"}else{"pending"}).bind(time+30_000).execute(&self.pool).await?;
        Ok(done)
    }
}
