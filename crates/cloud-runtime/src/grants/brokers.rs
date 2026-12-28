//! Installed harnesses share one engine, with credentials requested only on use.
use super::*;
use zuse_protocol::HarnessId;

#[derive(Clone)]
pub struct ProviderBrokers {
    brokers: Vec<Arc<ProviderBroker>>,
}
fn provider(harness: HarnessId) -> Option<CloudAuthProvider> {
    match harness {
        HarnessId::ClaudeCode => Some(CloudAuthProvider::Claude),
        HarnessId::Codex => Some(CloudAuthProvider::Codex),
        HarnessId::Grok => Some(CloudAuthProvider::Grok),
        HarnessId::Antigravity => Some(CloudAuthProvider::Antigravity),
        _ => None,
    }
}
fn selected_provider(harness: HarnessId, model: Option<&str>) -> Option<CloudAuthProvider> {
    if harness == HarnessId::Zuse {
        match model.and_then(zuse_protocol::cloud_catalog::native_provider)? {
            "codex" => Some(CloudAuthProvider::Codex),
            _ => Some(CloudAuthProvider::Grok),
        }
    } else {
        provider(harness)
    }
}
impl ProviderBrokers {
    pub fn new(brokers: Vec<Arc<ProviderBroker>>) -> Self {
        Self { brokers }
    }
    pub fn bind_usage_resume(&self, core: &zuse_engine::EngineCore) {
        let brokers = self.brokers.clone();
        let workspace = core.workspace.clone();
        core.sessions
            .set_usage_resume_connection(Arc::new(move |harness, source| {
                let model = source
                    .as_ref()
                    .and_then(|(session, _)| workspace.chat_config(session))
                    .and_then(|c| c.model);
                let selected = selected_provider(harness, model.as_deref());
                let broker = selected
                    .and_then(|provider| brokers.iter().find(|broker| broker.provider == provider))
                    .cloned();
                Box::pin(async move {
                    let Some(broker) = broker else {
                        return Ok(None);
                    };
                    if let Some((session, message)) = source {
                        let boot = broker.bootstrap.borrow().clone();
                        if boot.zuse_account_id.starts_with("organization:") {
                            broker
                            .authority
                            .post(
                                &boot.workspace_id,
                                &["runtime", "commands", "usage-resume"],
                                &boot.runtime_credential,
                                &serde_json::json!({"sessionId": session, "messageId": message}),
                            )
                            .await
                            .map_err(|_| {
                                zuse_engine::EngineError::Other(
                                    "The sender can no longer resume this turn.".into(),
                                )
                            })?;
                        }
                        broker.resume_credential().await.map_err(|_| {
                            zuse_engine::EngineError::Other(
                                "Reconnect the account used for this turn.".into(),
                            )
                        })?;
                    }
                    let state = broker.state.lock().await;
                    let binding = state.cached.as_ref().and(state.connection.clone());
                    Ok(binding)
                })
            }));
    }
    pub fn codex(&self) -> Option<&ProviderBroker> {
        self.brokers
            .iter()
            .find(|broker| broker.provider == CloudAuthProvider::Codex)
            .map(Arc::as_ref)
    }
    /// The account a run names is the one its agent starts on.
    pub async fn use_account(&self, run: &zuse_protocol::RunRequest) {
        let selected = run
            .harness
            .and_then(|harness| selected_provider(harness, run.model.as_deref()));
        if let Some(account) = zuse_protocol::cloud_account(&run.model_options)
            && let Some(broker) = self.brokers.iter().find(|b| Some(b.provider) == selected)
        {
            broker.use_account(account).await;
        }
    }
    pub async fn resume_retained(
        &self,
        core: &zuse_engine::EngineCore,
        boot: &CloudRuntimeBootstrap,
    ) -> Result<()> {
        let mut needed = Vec::new();
        for id in crate::lifecycle::family(core, boot)? {
            let model = core.workspace.chat_config(&id).and_then(|c| c.model);
            let selected = core
                .sessions
                .live_harness(&id)
                .and_then(|h| selected_provider(h, model.as_deref()));
            if let Some(selected) = selected
                && !needed.contains(&selected)
            {
                needed.push(selected);
            }
        }
        for selected in needed {
            let broker = self
                .brokers
                .iter()
                .find(|broker| broker.provider == selected)
                .ok_or_else(|| anyhow::anyhow!("runtime_agent_not_installed"))?;
            broker.resume_credential().await?;
        }
        Ok(())
    }
}

#[async_trait::async_trait]
impl zuse_engine::harness_models::Accounts for ProviderBrokers {
    async fn before_turn(&self) -> Result<(), zuse_engine::harness_models::Error> {
        for broker in self.brokers.iter().filter(|b| {
            matches!(
                b.provider,
                CloudAuthProvider::Codex | CloudAuthProvider::Grok
            )
        }) {
            let _ = broker.resume_credential().await;
        }
        Ok(())
    }
    async fn list(
        &self,
    ) -> Result<Vec<zuse_engine::harness_models::Connection>, zuse_engine::harness_models::Error>
    {
        let mut rows = Vec::new();
        for broker in self.brokers.iter().filter(|b| {
            matches!(
                b.provider,
                CloudAuthProvider::Codex | CloudAuthProvider::Grok
            )
        }) {
            if let Ok(access) = self.access(broker.provider.id()).await {
                rows.push(access.connection());
            }
        }
        Ok(rows)
    }
    /// The provider refused the credential: ask the server for a renewed
    /// one (an Unauthorized grant refreshes the sign-in, and marks the
    /// connection for reconnect when the refresh fails).
    async fn reauthorize(&self, id: &str) -> Result<(), zuse_engine::harness_models::Error> {
        let broker = self
            .brokers
            .iter()
            .find(|b| b.provider.id() == id)
            .ok_or(zuse_engine::harness_models::Error::AccountsUnavailable)?;
        match broker.resolve_credential(true, None).await {
            Ok(_) => Ok(()),
            Err(error) => {
                let reconnect = format!("{error:#}").contains("reconnect-required");
                tracing::warn!(
                    provider = id,
                    reconnect,
                    "Renewing a refused sign-in failed"
                );
                Err(if reconnect {
                    zuse_engine::harness_models::reauthorization_required()
                } else {
                    zuse_engine::harness_models::Error::AccountsUnavailable
                })
            }
        }
    }
    async fn access(
        &self,
        id: &str,
    ) -> Result<zuse_engine::harness_models::ModelAccess, zuse_engine::harness_models::Error> {
        let broker = self
            .brokers
            .iter()
            .find(|b| b.provider.id() == id)
            .ok_or(zuse_engine::harness_models::Error::AccountsUnavailable)?;
        let access = broker
            .credential()
            .await
            .map_err(|_| zuse_engine::harness_models::Error::AccountsUnavailable)?;
        zuse_engine::harness_models::ModelAccess::cli(
            id,
            access.secret.to_string(),
            access.method == "api-key",
            access.proxy_base_url.as_deref(),
            access.account_id.as_deref(),
        )
    }
}
