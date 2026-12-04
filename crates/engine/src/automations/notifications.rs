//! Local email outbox. Hosted notifications are delivered by the cloud bridge.
use super::*;
use sha2::{Digest, Sha256};

pub(super) fn email_configured() -> bool {
    [
        "ZUSE_AUTOMATION_EMAIL_API_KEY",
        "ZUSE_AUTOMATION_EMAIL_FROM",
    ]
    .iter()
    .all(|name| std::env::var(name).is_ok_and(|value| !value.trim().is_empty()))
}
impl Automations {
    pub(super) fn start_notifications(&self) {
        let mut task = self
            .inner
            .notification_task
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if task.is_some() {
            return;
        }
        let weak = Arc::downgrade(&self.inner);
        let stop = self.inner.stop.clone();
        let mut changes = self.watch();
        *task = Some(tokio::spawn(async move {
            loop {
                let Some(inner) = weak.upgrade() else { break };
                let service = Automations { inner };
                let result = tokio::select! {_=stop.cancelled()=>break,result=service.deliver_local_notifications()=>result};
                if let Err(error) = result {
                    tracing::warn!(%error,"Automation notifications will retry");
                }
                changes.borrow_and_update();
                let deadline = if !service.inner.remote_schedules.load(Ordering::Acquire)
                    && email_configured()
                {
                    service
                        .inner
                        .store
                        .read()
                        .runs
                        .iter()
                        .filter(|r| {
                            r.view.status.terminal()
                                && !r.notification_sent
                                && !r.config.notifications.is_empty()
                                && r.config
                                    .notifications
                                    .iter()
                                    .all(|n| n.channel == NotificationChannel::Email)
                        })
                        .map(|r| r.notification_retry_at)
                        .min()
                } else {
                    None
                };
                let delay = deadline
                    .map(|at| (at - crate::now_ms()).max(1000) as u64)
                    .unwrap_or(86_400_000);
                drop(service);
                tokio::select! {_=stop.cancelled()=>break,changed=changes.changed()=>if changed.is_err(){break},_=tokio::time::sleep(std::time::Duration::from_millis(delay))=>{}}
            }
        }));
    }
    pub(super) async fn deliver_local_notifications(&self) -> Result<()> {
        if self.inner.remote_schedules.load(Ordering::Acquire) || !email_configured() {
            return Ok(());
        }
        let key = std::env::var("ZUSE_AUTOMATION_EMAIL_API_KEY")
            .map_err(|_| "Email credentials changed")?;
        let from =
            std::env::var("ZUSE_AUTOMATION_EMAIL_FROM").map_err(|_| "Email credentials changed")?;
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(15))
            .build()
            .map_err(|e| e.to_string())?;
        for r in self
            .inner
            .store
            .read()
            .runs
            .into_iter()
            .filter(|r| {
                r.view.status.terminal()
                    && !r.notification_sent
                    && !r.config.notifications.is_empty()
                    && r.notification_retry_at <= crate::now_ms()
                    && r.config
                        .notifications
                        .iter()
                        .all(|n| n.channel == NotificationChannel::Email)
            })
            .take(10)
        {
            // Persist the retry deadline before contacting the provider, including
            // uncertain responses. A failed destination must not block other runs.
            self.inner.store.update(|state| {
                let pending = state
                    .runs
                    .iter_mut()
                    .find(|v| v.view.id == r.view.id)
                    .ok_or("Run not found")?;
                pending.notification_attempts = pending.notification_attempts.saturating_add(1);
                pending.notification_retry_at = crate::now_ms()
                    + (30_000i64 << pending.notification_attempts.min(7)).min(3_600_000);
                Ok(())
            })?;
            let mut complete = true;
            for notification in &r.config.notifications {
                if r.notification_delivered.contains(&notification.destination) {
                    continue;
                }
                let response=http.post("https://api.resend.com/emails").bearer_auth(&key)
                    .header("Idempotency-Key",format!("automation:{}:{:x}",r.view.id,Sha256::digest(notification.destination.as_bytes())))
                    .json(&serde_json::json!({"from":from,"to":[notification.destination],"subject":r.config.name,"text":super::cloud::completion_text(&r.view)})).send().await;
                if !response.is_ok_and(|response| response.status().is_success()) {
                    complete = false;
                    tracing::warn!("Automation email delivery deferred");
                    continue;
                }
                self.inner.store.update(|state| {
                    let pending = state
                        .runs
                        .iter_mut()
                        .find(|v| v.view.id == r.view.id)
                        .ok_or("Run not found")?;
                    pending
                        .notification_delivered
                        .push(notification.destination.clone());
                    Ok(())
                })?;
            }
            if complete {
                self.notification_sent(&r.view.id)?;
            }
        }
        Ok(())
    }
}
