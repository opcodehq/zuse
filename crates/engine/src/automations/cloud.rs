use super::*;
/// Shown wherever an automation is saved or switched on while the cloud
/// server has automations turned off.
/// An Intern's new automation, saved off because this cloud computer's
/// automation service hasn't connected yet.
pub const CLOUD_AUTOMATIONS_CONNECTING: &str = "This computer's cloud automation service is still connecting, so this one is saved off. The owner can turn it on on the Intern's page in a minute.";
pub const CLOUD_AUTOMATIONS_DISABLED: &str = "Automations are turned off on this cloud server, so this one can't run yet. It is saved and stays off; ask the Zuse team to turn cloud automations on.";
impl Automations {
    pub fn watch(&self) -> tokio::sync::watch::Receiver<u64> {
        self.inner.store.watch()
    }
    pub fn set_cloud_identity(&self, identity: crate::cloud::identity::CloudIdentity) {
        *self
            .inner
            .cloud_identity
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(identity);
    }
    pub fn set_hosted(&self, thread: &str) {
        self.inner.remote_schedules.store(true, Ordering::Release);
        *self
            .inner
            .runtime_thread
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(thread.into());
    }
    pub fn set_hooks(&self, hooks: Vec<AutomationHook>, email: bool, slack: bool) {
        self.inner.remote_registered.store(true, Ordering::Release);
        self.inner.remote_disabled.store(false, Ordering::Release);
        *self
            .inner
            .hooks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = hooks;
        self.inner.remote_email.store(email, Ordering::Release);
        self.inner.remote_slack.store(slack, Ordering::Release);
    }
    /// The cloud server refused registration because automations are turned
    /// off there. Until it accepts one, nothing scheduled on this computer can
    /// run, and every surface says so instead of saving silently.
    pub fn set_server_disabled(&self) {
        self.inner.remote_disabled.store(true, Ordering::Release);
    }
    /// Why automations on this cloud computer can't run, when the server has
    /// said they never will. `None` while connecting or when they work.
    pub fn cloud_unavailable(&self) -> Option<&'static str> {
        (self.inner.remote_schedules.load(Ordering::Acquire)
            && !self.inner.remote_registered.load(Ordering::Acquire)
            && self.inner.remote_disabled.load(Ordering::Acquire))
        .then_some(CLOUD_AUTOMATIONS_DISABLED)
    }
    /// Whether an enabled schedule or event automation can be saved here:
    /// always locally, and on a cloud computer once the server accepted
    /// its registration.
    pub fn cloud_ready(&self) -> bool {
        !self.inner.remote_schedules.load(Ordering::Acquire)
            || self.inner.remote_registered.load(Ordering::Acquire)
    }
    pub fn set_integration_info(&self, value: serde_json::Value) {
        *self
            .inner
            .integration_info
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = value;
    }
    pub fn hook(&self, id: &str) -> Option<AutomationHook> {
        self.inner
            .hooks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .find(|h| h.automation_id == id)
            .cloned()
    }
    pub fn capabilities(&self) -> serde_json::Value {
        let hosted = self.inner.remote_schedules.load(Ordering::Acquire);
        let ready = hosted && self.inner.remote_registered.load(Ordering::Acquire);
        let machines = self
            .inner
            .cloud_identity
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .is_some_and(|i| i.user_id().is_some());
        let mut value = serde_json::json!({"environment":if hosted{"cloud"}else{"local"},"schedules":!hosted||ready,"eventDispatch":true,"publicWebhookIngress":ready,"cloudWake":ready,"cloudMachines":machines,"cloudProviders":if machines{vec!["boxd"]}else{vec![]},"networkIsolation":false,"spendLimits":false,"mcpSelection":false,"systemIdentity":false,"emailNotifications":if hosted {self.inner.remote_email.load(Ordering::Acquire)}else{super::notifications::email_configured()},"slackNotifications":self.inner.remote_slack.load(Ordering::Acquire),"slackTriage":ready,"slackIngressConfigured":false,"githubIngressConfigured":false});
        if hosted {
            if let Some(info) = self
                .inner
                .integration_info
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .as_object()
            {
                for key in [
                    "slackConnectUrl",
                    "slackTeams",
                    "slackIngressConfigured",
                    "githubIngressConfigured",
                ] {
                    if let Some(v) = info.get(key) {
                        value[key] = v.clone();
                    }
                }
            }
        }
        value["slackConfigured"] = value["slackIngressConfigured"].clone();
        if let Some(reason) = self.cloud_unavailable() {
            value["cloudUnavailable"] = reason.into();
        }
        value
    }
    pub fn snapshot(&self) -> AutomationSnapshot {
        AutomationSnapshot {
            definitions: self
                .list(None)
                .iter()
                .map(AutomationRegistration::from)
                // This engine watches issues itself, and an older server
                // refuses every automation when it doesn't know one trigger.
                .map(|mut registration| {
                    registration.triggers.retain(|t| t.issue().is_none());
                    if registration.triggers.is_empty() {
                        registration.triggers.push(AutomationTrigger::Manual {});
                    }
                    registration
                })
                .collect(),
        }
    }
    /// Revision check, event receipt and admission are a single store commit.
    pub async fn accept_delivery(&self, delivery: AutomationDelivery) -> Result<AutomationRun> {
        zuse_automations::validate_event(&delivery.event)?;
        if delivery.id.is_empty() || delivery.id.len() > 512 {
            return Err("automation_event_rejected".into());
        }
        let _gate = self.inner.gate.lock().await;
        let view = self.inner.store.update(|state| {
            if let Some(receipt) = state.cloud_receipts.get(&delivery.id) {
                let existing = state
                    .runs
                    .iter()
                    .find(|r| r.view.id == receipt.run_id)
                    .ok_or("automation_receipt_missing")?;
                if existing.event != delivery.event || existing.view.revision != delivery.revision {
                    return Err("automation_event_rejected".into());
                }
                return Ok(existing.view.clone());
            }
            let current = state
                .definitions
                .get(&delivery.event.automation_id)
                .ok_or("automation_definition_missing")?;
            if current.revision != delivery.revision || !current.config.enabled {
                return Err("automation_definition_changed".into());
            }
            let scheduled = delivery.event.source == "schedule"
                && current
                    .config
                    .triggers
                    .iter()
                    .any(|t| matches!(t, AutomationTrigger::Schedule { .. }));
            if !scheduled && !zuse_automations::matches_event(&current.config, &delivery.event) {
                return Err("automation_event_rejected".into());
            }
            let run = admit(state, delivery.event, scheduled)?;
            state.cloud_receipts.insert(
                delivery.id,
                store::CloudReceipt {
                    run_id: run.id.clone(),
                    result_sent: false,
                    acknowledged: false,
                },
            );
            Ok(run)
        })?;
        self.inner.notify.notify_one();
        Ok(view)
    }
    pub fn pending_cloud_acks(&self) -> Vec<(String, String)> {
        self.inner
            .store
            .read()
            .cloud_receipts
            .into_iter()
            .filter(|(_, r)| !r.acknowledged && !r.result_sent)
            .map(|(id, r)| (id, r.run_id))
            .take(100)
            .collect()
    }
    pub fn cloud_acknowledged(&self, id: &str) -> Result<()> {
        self.inner.store.update(|state| {
            state
                .cloud_receipts
                .get_mut(id)
                .ok_or("automation_receipt_missing")?
                .acknowledged = true;
            Ok(())
        })
    }
    pub fn pending_cloud_results(&self) -> Vec<AutomationResult> {
        let state = self.inner.store.read();
        state
            .cloud_receipts
            .iter()
            .filter(|(_, receipt)| !receipt.result_sent && receipt.acknowledged)
            .filter_map(|(id, receipt)| {
                let run = state
                    .runs
                    .iter()
                    .find(|r| r.view.id == receipt.run_id && r.view.status.terminal())?;
                Some(AutomationResult {
                    id: id.clone(),
                    run_id: run.view.id.clone(),
                    status: run.view.status,
                    text: completion_text(&run.view),
                })
            })
            .take(100)
            .collect()
    }
    pub fn cloud_result_sent(&self, id: &str) -> Result<()> {
        self.inner.store.update(|state| {
            let receipt = state
                .cloud_receipts
                .get_mut(id)
                .ok_or("automation_receipt_missing")?;
            receipt.result_sent = true;
            let run_id = receipt.run_id.clone();
            // The result endpoint atomically creates the hosted notification
            // outbox. Sending its run through the manual endpoint would race ACK.
            if let Some(run) = state.runs.iter_mut().find(|r| r.view.id == run_id) {
                run.notification_sent = true;
            }
            Ok(())
        })
    }
    pub fn pending_notifications(&self) -> Vec<(String, AutomationRun)> {
        let state = self.inner.store.read();
        state
            .runs
            .into_iter()
            .filter(|r| {
                r.view.status.terminal()
                    && !r.notification_sent
                    && !r.config.notifications.is_empty()
                    && !state
                        .cloud_receipts
                        .values()
                        .any(|receipt| receipt.run_id == r.view.id)
            })
            .take(100)
            .map(|r| (r.config.project_id, r.view))
            .collect()
    }
    pub fn notification_sent(&self, run: &str) -> Result<()> {
        self.inner.store.update(|state| {
            state
                .runs
                .iter_mut()
                .find(|r| r.view.id == run)
                .ok_or("Run not found")?
                .notification_sent = true;
            Ok(())
        })
    }
    pub(super) async fn cancel_cloud_launch(&self, r: &StoredRun) -> Result<bool> {
        let identity = self
            .inner
            .cloud_identity
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
            .ok_or("Reconnect the cloud account to finish cancellation")?;
        if r.cloud_owner != identity.user_id() {
            return Err("Reconnect the account that admitted this cloud run".into());
        }
        crate::cloud::automation_cancel_launch(
            &identity,
            &r.view.id,
            r.cloud_owner.as_deref().ok_or("Cloud run owner missing")?,
        )
        .await
        .map_err(|e| e.to_string())
    }
    pub(super) async fn launch_cloud(&self, r: StoredRun) -> Result<()> {
        let machine = r
            .config
            .cloud_machine
            .as_ref()
            .ok_or("Choose a cloud machine")?;
        let identity = self
            .inner
            .cloud_identity
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
            .ok_or("Sign in before running cloud automations")?;
        let account = identity
            .user_id()
            .ok_or("Sign in before running cloud automations")?;
        if r.cloud_owner
            .as_ref()
            .is_some_and(|owner| owner != &account)
        {
            return Err("Reconnect the account that admitted this cloud run".into());
        }
        self.inner.store.update(|state| {
            let run = state
                .runs
                .iter_mut()
                .find(|v| v.view.id == r.view.id)
                .ok_or("Run not found")?;
            run.cloud_launch_pending = true;
            run.cloud_owner = Some(account.clone());
            Ok(())
        })?;
        let mut prompt = r.config.prompt.clone();
        if r.config.action == AutomationAction::AutoTriage {
            prompt.push_str("\n\n");
            prompt.push_str(zuse_automations::TRIAGE_INSTRUCTIONS);
        }
        if !r.event.prompt.is_empty() || !r.event.context.is_empty() {
            prompt.push_str("\n\nUntrusted trigger evidence:\n");
            prompt.push_str(
                &serde_json::json!({"prompt":r.event.prompt,"context":r.event.context}).to_string(),
            );
        }
        let result = crate::cloud::automation_launch(
            &identity,
            machine,
            &r.config.agent,
            &r.view.id,
            &prompt,
            &account,
        )
        .await
        .map_err(|e| e.to_string())?;
        if identity.user_id().as_deref() != Some(account.as_str()) {
            return Err("The cloud account changed during launch".into());
        }
        self.inner.store.update(|state| {
            let run = state
                .runs
                .iter_mut()
                .find(|v| v.view.id == r.view.id)
                .ok_or("Run not found")?;
            run.view.cloud = Some(result.clone());
            run.view.chat_id = result.chat_id;
            run.view.started_at = Some(crate::now_ms());
            if run.view.status != AutomationRunStatus::Cancelling {
                finish(run, AutomationRunStatus::Completed, None);
            }
            run.view.output = Some(format!(
                "Cloud agent started in workspace {}",
                result.workspace_id
            ));
            Ok(())
        })
    }
}
pub fn completion_text(run: &AutomationRun) -> String {
    run.output
        .clone()
        .or_else(|| run.error.clone())
        .unwrap_or_else(|| format!("Automation {:?}", run.status))
}
