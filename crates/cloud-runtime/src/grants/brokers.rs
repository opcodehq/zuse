//! Installed harnesses share one engine, with credentials requested only on use.
use super::*;
use zuse_protocol::HarnessId;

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
impl ProviderBrokers {
    pub fn new(brokers: Vec<Arc<ProviderBroker>>) -> Self {
        Self { brokers }
    }
    pub fn bind_usage_resume(&self, core: &zuse_engine::EngineCore) {
        let brokers = self.brokers.clone();
        let workspace = core.workspace.clone();
        core.sessions
            .set_usage_resume_connection(Arc::new(move |harness, source| {
                let harness = if harness == HarnessId::Zuse {
                    source
                        .as_ref()
                        .and_then(|(session, _)| workspace.chat_config(session))
                        .and_then(|config| config.model)
                        .as_deref()
                        .and_then(zuse_protocol::cloud_catalog::native_provider)
                        .map(|p| {
                            if p == "codex" {
                                HarnessId::Codex
                            } else {
                                HarnessId::Grok
                            }
                        })
                        .unwrap_or(harness)
                } else {
                    harness
                };
                let broker = provider(harness)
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
    pub async fn resume_retained(
        &self,
        core: &zuse_engine::EngineCore,
        boot: &CloudRuntimeBootstrap,
    ) -> Result<()> {
        let mut needed = Vec::new();
        for id in crate::lifecycle::family(core, boot)? {
            let harness = core.sessions.live_harness(&id).map(|h| {
                if h == HarnessId::Zuse {
                    core.workspace
                        .chat_config(&id)
                        .and_then(|c| c.model)
                        .as_deref()
                        .and_then(zuse_protocol::cloud_catalog::native_provider)
                        .map(|p| {
                            if p == "codex" {
                                HarnessId::Codex
                            } else {
                                HarnessId::Grok
                            }
                        })
                        .unwrap_or(h)
                } else {
                    h
                }
            });
            if let Some(selected) = harness.and_then(provider)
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
