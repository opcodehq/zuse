use super::*;
use crate::db::wake::AUTOMATION_CHANNEL;
use crate::{
    access::{Access, Scope},
    auth::Principal,
};
use sqlx::postgres::PgListener;

/// The workspace whose command long-polls an automation notification wakes:
/// work-queue payloads (`ingress`, `outbox`, `cancel-launch`) wake every one.
pub(crate) fn automation_workspace(payload: &str) -> Arc<str> {
    match payload {
        "ingress" | "outbox" | "cancel-launch" => Arc::from(""),
        workspace => Arc::from(workspace),
    }
}

impl RuntimeControl {
    pub fn automations_enabled(&self) -> bool {
        self.automations.is_some()
    }
    /// Forwards [`AUTOMATION_CHANNEL`] notifications to this process's
    /// command long-polls when `serve` has no database wakeups (`LISTEN`
    /// disabled or unavailable). With wakeups, [`RuntimeControl::attach_wakeups`]
    /// forwards them from the wakeups `LISTEN` connection instead.
    ///
    /// A listener holds its connection for as long as it runs, so it gets a
    /// private single-connection pool (`<application name>-automation-listen`)
    /// and never takes one of the shared pool's few connections.
    pub async fn automation_notifications_listener(&self) -> Result<(), ApiError> {
        let options = self.pool.connect_options();
        let name = format!(
            "{}-automation-listen",
            options.get_application_name().unwrap_or("zuse-cloud")
        );
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .min_connections(0)
            .acquire_timeout(self.pool.options().get_acquire_timeout())
            .idle_timeout(None)
            .max_lifetime(None)
            .connect_lazy_with((*options).clone().application_name(&name));
        let result = async {
            let mut listener = PgListener::connect_with(&pool).await?;
            listener.listen(AUTOMATION_CHANNEL).await?;
            // Anything sent before this connection listened may be lost.
            let _ = self.mailbox_changes.send(Arc::from(""));
            loop {
                let notification = listener.recv().await?;
                let _ = self
                    .mailbox_changes
                    .send(automation_workspace(notification.payload()));
            }
        }
        .await;
        pool.close().await;
        result
    }
    /// Dedicated deadline/notification-driven worker. It does not scan on a cron.
    pub async fn automation_worker(&self, once: bool) -> Result<(), ApiError> {
        self.automation_settings()?;
        self.automation_ready().await?;
        let mut listener = PgListener::connect_with(&self.pool).await?;
        listener.listen(AUTOMATION_CHANNEL).await?;
        loop {
            if let Err(error) = self.automation_once(now()).await {
                if once {
                    return Err(error);
                }
                tracing::warn!(code = error.code, "Automation worker retrying");
                tokio::select! { _=tokio::signal::ctrl_c()=>return Ok(()), _=tokio::time::sleep(Duration::from_secs(5))=>{} }
                continue;
            }
            if once {
                return Ok(());
            }
            let next:Option<i64>=sqlx::query_scalar("SELECT MIN(deadline) FROM (SELECT MIN(next_run_at) AS deadline FROM zuse_rust_automation_registrations WHERE enabled AND ($1 OR workspace_id<>account_id OR account_id NOT LIKE 'organization:%') UNION ALL SELECT MIN(CASE WHEN state='processing' THEN lease_until ELSE next_attempt_at END) FROM zuse_rust_automation_ingress WHERE state IN ('pending','processing') UNION ALL SELECT MIN(CASE WHEN state='sending' THEN lease_until ELSE next_attempt_at END) FROM zuse_rust_automation_outbox WHERE state IN ('pending','sending') UNION ALL SELECT MIN(next_attempt_at) FROM zuse_rust_automation_events WHERE state='pending' AND ($1 OR workspace_id<>account_id OR account_id NOT LIKE 'organization:%') UNION ALL SELECT MIN(expires_at) FROM zuse_rust_automation_events UNION ALL SELECT MIN(expires_at) FROM zuse_rust_automation_ingress UNION ALL SELECT MIN(expires_at) FROM zuse_rust_automation_outbox UNION ALL SELECT MIN(next_attempt_at) FROM zuse_rust_automation_launch_cancellations WHERE state='pending') deadlines").bind(workspace::enabled()).fetch_one(&self.pool).await?;
            let delay = std::time::Duration::from_millis(
                next.map(|t| (t - now()).clamp(1000, 86_400_000) as u64)
                    .unwrap_or(86_400_000),
            );
            tokio::select! {_=tokio::signal::ctrl_c()=>return Ok(()),event=listener.recv()=>{if event.is_err(){return Err(unavailable())}},_=tokio::time::sleep(delay)=>{}}
        }
    }
    pub async fn automation_once(&self, time: i64) -> Result<Value, ApiError> {
        self.automation_once_at(time, workspace::enabled()).await
    }

    pub(super) async fn automation_once_at(
        &self,
        time: i64,
        include_workspace: bool,
    ) -> Result<Value, ApiError> {
        self.automation_settings()?;
        for table in [
            "zuse_rust_automation_events",
            "zuse_rust_automation_ingress",
            "zuse_rust_automation_outbox",
        ] {
            sqlx::query(&format!("DELETE FROM {table} WHERE expires_at<=$1"))
                .bind(time)
                .execute(&self.pool)
                .await?;
        }
        let cancellations:Vec<(String,String,String)>=sqlx::query_as("SELECT account_id,launch_key,run_id FROM zuse_rust_automation_launch_cancellations WHERE state='pending' AND next_attempt_at<=$1 ORDER BY next_attempt_at LIMIT 10").bind(time).fetch_all(&self.pool).await?;
        for (owner, key, run) in cancellations {
            self.advance_launch_cancellation(&owner, &key, &run, time)
                .await?;
        }
        let due:Vec<(String,String)>=sqlx::query_as("SELECT workspace_id,automation_id FROM zuse_rust_automation_registrations WHERE enabled AND next_run_at<=$1 AND ($2 OR workspace_id<>account_id OR account_id NOT LIKE 'organization:%') ORDER BY next_run_at LIMIT 100").bind(time).bind(include_workspace).fetch_all(&self.pool).await?;
        let mut scheduled = 0;
        for (workspace, automation) in due {
            match self
                .advance_automation_schedule(&workspace, &automation, time)
                .await
            {
                Ok(n) => scheduled += n,
                Err(e) => {
                    tracing::warn!(code = e.code, "Automation schedule deferred");
                    sqlx::query("UPDATE zuse_rust_automation_registrations SET next_run_at=$3 WHERE workspace_id=$1 AND automation_id=$2 AND next_run_at<=$4").bind(&workspace).bind(&automation).bind(time+60_000).bind(time).execute(&self.pool).await?;
                }
            }
        }
        let mut ingress = 0;
        let mut outbox = 0;
        for _ in 0..10 {
            let token = uuid::Uuid::new_v4().to_string();
            let row:Option<Value>=sqlx::query_scalar("WITH candidate AS (SELECT id FROM zuse_rust_automation_ingress WHERE expires_at>$1 AND ((state='pending' AND next_attempt_at<=$1) OR (state='processing' AND lease_until<=$1)) ORDER BY next_attempt_at FOR UPDATE SKIP LOCKED LIMIT 1) UPDATE zuse_rust_automation_ingress i SET state='processing',lease_token=$2,lease_until=$3,attempts=attempts+1 FROM candidate c WHERE i.id=c.id RETURNING to_jsonb(i)").bind(time).bind(&token).bind(time+120_000).fetch_optional(&self.pool).await?;
            let Some(row) = row else { break };
            let id = required(&row, "id")?;
            let owner = required(&row, "account_id")?;
            let outcome = async {
                let payload: Value = serde_json::from_slice(
                    &self
                        .master
                        .open_api(
                            &format!("rust-automation-ingress:{owner}:{id}"),
                            required(&row, "sealed")?,
                        )
                        .map_err(|_| unavailable())?,
                )
                .map_err(|_| unavailable())?;
                if let Some(event) = self
                    .normalize_ingress(owner, required(&row, "source")?, payload)
                    .await?
                {
                    self.dispatch_owner_event(owner, event, time).await?;
                    Ok::<_, ApiError>("completed")
                } else {
                    Ok("rejected")
                }
            }
            .await;
            let (state, error) = match outcome {
                Ok(state) => (state, None),
                Err(e) => ("pending", Some(e.code)),
            };
            let attempts = row["attempts"].as_i64().unwrap_or(1);
            sqlx::query("UPDATE zuse_rust_automation_ingress SET state=$3,lease_token=NULL,lease_until=NULL,next_attempt_at=$4,error_code=$5 WHERE id=$1 AND lease_token=$2 AND lease_until>$6").bind(id).bind(&token).bind(state).bind(time+retry_delay(attempts)).bind(error).bind(now()).execute(&self.pool).await?;
            ingress += 1;
        }
        let wakes:Vec<Value>=sqlx::query_scalar("SELECT to_jsonb(e) FROM zuse_rust_automation_events e WHERE state='pending' AND next_attempt_at<=$1 AND expires_at>$1 AND ($2 OR workspace_id<>account_id OR account_id NOT LIKE 'organization:%') ORDER BY next_attempt_at LIMIT 10").bind(time).bind(include_workspace).fetch_all(&self.pool).await?;
        for event in wakes {
            let id = required(&event, "id")?;
            let workspace = required(&event, "workspace_id")?;
            let owner = required(&event, "account_id")?;
            let claimed=sqlx::query("UPDATE zuse_rust_automation_events SET attempts=attempts+1,next_attempt_at=$2 WHERE id=$1 AND state='pending' AND next_attempt_at<=$3").bind(id).bind(time+retry_delay(event["attempts"].as_i64().unwrap_or(0)+1)).bind(time).execute(&self.pool).await?.rows_affected();
            if claimed == 0 {
                continue;
            }
            if workspace::definition_scope(workspace, owner) {
                self.advance_workspace_automation(&event, time).await?;
                continue;
            }
            let outcome = async {
                let payload: AutomationDispatch = serde_json::from_slice(
                    &self
                        .master
                        .open_api(
                            &format!("rust-automation-event:{workspace}:{id}"),
                            required(&event, "sealed")?,
                        )
                        .map_err(|_| unavailable())?,
                )
                .map_err(|_| unavailable())?;
                let eligible:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM zuse_rust_automation_registrations r JOIN api_cloud_workspaces w USING(workspace_id) WHERE r.workspace_id=$1 AND r.automation_id=$2 AND r.revision=$3 AND r.enabled AND r.account_id=$4 AND w.account_id=$4 AND w.desired_state NOT IN ('deleted','archived'))").bind(workspace).bind(required(&event,"automation_id")?).bind(event["revision"].as_i64()).bind(owner).fetch_one(&self.pool).await?;
                if !eligible || !self.automation_origin_current(owner, &payload).await? {
                    sqlx::query("UPDATE zuse_rust_automation_events SET state='rejected',error_code='definition_or_source_changed' WHERE id=$1 AND state='pending'").bind(id).execute(&self.pool).await?;
                    return Ok::<(), ApiError>(());
                }
                let access = Access {
                    actor: Principal {
                        account_id: owner.into(),
                    },
                    scope: Scope::Personal,
                    owner_id: owner.into(),
                    membership: None,
                };
                let command = format!(
                    "automation-wake:{id}:{}",
                    event["attempts"].as_i64().unwrap_or(0) + 1
                );
                self.lifecycle_action(workspace,&access,zuse_protocol::cloud_lifecycle::Action::Resume,Some(&command),time).await?;
                Ok::<(), ApiError>(())
            }.await;
            if let Err(error) = outcome {
                sqlx::query("UPDATE zuse_rust_automation_events SET error_code=$2 WHERE id=$1")
                    .bind(id)
                    .bind(error.code)
                    .execute(&self.pool)
                    .await?;
            }
        }
        for _ in 0..10 {
            let token = uuid::Uuid::new_v4().to_string();
            let row:Option<Value>=sqlx::query_scalar("WITH candidate AS (SELECT id FROM zuse_rust_automation_outbox WHERE expires_at>$1 AND ((state='pending' AND next_attempt_at<=$1) OR (state='sending' AND lease_until<=$1)) ORDER BY next_attempt_at FOR UPDATE SKIP LOCKED LIMIT 1) UPDATE zuse_rust_automation_outbox o SET state='sending',lease_token=$2,lease_until=$3,attempts=attempts+1 FROM candidate c WHERE o.id=c.id RETURNING to_jsonb(o)").bind(time).bind(&token).bind(time+120_000).fetch_optional(&self.pool).await?;
            let Some(row) = row else { break };
            let outcome = self.deliver_outbox(&row).await;
            let (state, error) = match outcome {
                Ok(true) => ("delivered", None),
                Ok(false) => ("cancelled", None),
                Err(e) => ("pending", Some(e.code)),
            };
            sqlx::query("UPDATE zuse_rust_automation_outbox SET state=$3,lease_token=NULL,lease_until=NULL,next_attempt_at=$4,error_code=$5 WHERE id=$1 AND lease_token=$2 AND lease_until>$6").bind(required(&row,"id")?).bind(token).bind(state).bind(time+retry_delay(row["attempts"].as_i64().unwrap_or(1))).bind(error).bind(now()).execute(&self.pool).await?;
            outbox += 1;
        }
        let _ = self.mailbox_changes.send(Arc::from(""));
        Ok(json!({"scheduled":scheduled,"ingress":ingress,"outbox":outbox}))
    }
    pub(super) async fn advance_automation_schedule(
        &self,
        workspace: &str,
        automation: &str,
        time: i64,
    ) -> Result<usize, ApiError> {
        if workspace::definition_scope(workspace, workspace) {
            return self
                .advance_workspace_schedule(workspace, automation, time)
                .await;
        }
        let mut tx = self.pool.begin().await?;
        let (row, _, _) = locked_workspace(&mut tx, workspace).await?;
        let r:Option<(String,Value)>=sqlx::query_as("SELECT sealed,cursors FROM zuse_rust_automation_registrations WHERE workspace_id=$1 AND automation_id=$2 AND account_id=$3 AND enabled AND next_run_at<=$4 FOR UPDATE").bind(workspace).bind(automation).bind(required(&row,"account_id")?).bind(time).fetch_optional(&mut *tx).await?;
        let Some((sealed, cursors)) = r else {
            return Ok(0);
        };
        if blocked(&row) || matches!(row["desired_state"].as_str(), Some("archived" | "deleted")) {
            sqlx::query("UPDATE zuse_rust_automation_registrations SET next_run_at=$3 WHERE workspace_id=$1 AND automation_id=$2").bind(workspace).bind(automation).bind(time+60_000).execute(&mut *tx).await?;
            tx.commit().await?;
            return Ok(0);
        }
        let r: AutomationRegistration = serde_json::from_slice(
            &self
                .master
                .open_api(&context(workspace, automation), &sealed)
                .map_err(|_| unavailable())?,
        )
        .map_err(|_| unavailable())?;
        let mut cursors: Vec<Option<i64>> =
            serde_json::from_value(cursors).map_err(|_| unavailable())?;
        if cursors.len() != r.triggers.len() {
            return Err(unavailable());
        }
        let mut count = 0;
        for (i, cursor) in cursors.iter_mut().enumerate() {
            if let Some(at) = *cursor
                && at <= time
            {
                let event = AutomationDispatch {
                    automation_id: automation.into(),
                    event_id: format!("schedule:{i}:{at}"),
                    source: "schedule".into(),
                    prompt: String::new(),
                    context: BTreeMap::new(),
                };
                if self
                    .insert_automation_event(&mut tx, &row, &r, &event, time)
                    .await?
                {
                    count += 1
                }
                *cursor = zuse_automations::schedule::next(&r.triggers[i], time)
                    .map_err(|_| invalid())?;
            }
        }
        sqlx::query("UPDATE zuse_rust_automation_registrations SET cursors=$3,next_run_at=$4 WHERE workspace_id=$1 AND automation_id=$2").bind(workspace).bind(automation).bind(serde_json::to_value(&cursors).map_err(|_|invalid())?).bind(cursors.iter().flatten().min().copied()).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(count)
    }
}
fn retry_delay(attempts: i64) -> i64 {
    (1000i64 << attempts.clamp(0, 12)).min(3_600_000)
}
