//! Tell the server which models this computer's signed-in agent advertises
//! (Antigravity), so the cloud picker lists what the local picker lists.
//!
//! The rows come from the harness's own discovery (`model_catalog`), the code
//! the local engine uses; nothing here reshapes them. It runs once per
//! process after the agent's first turn here, off the turn's path, and tries
//! again on a later turn if it failed. Older servers refuse the route, which
//! changes nothing: their pickers keep the curated list.
use super::TaskContext;
use std::sync::{Arc, atomic::Ordering};
use std::time::Duration;
use zuse_protocol::{HarnessId, cloud_catalog::AdvertisedModels};

/// How long the report waits after a turn starts, so the turn's own agent
/// process starts first.
const AFTER_TURN: Duration = Duration::from_secs(20);
/// The whole discovery, including the agent's sign-in.
const DISCOVERY_LIMIT: Duration = Duration::from_secs(120);

/// The server's key for an agent that advertises its own models.
pub(super) fn agent_key(harness: HarnessId) -> Option<&'static str> {
    zuse_protocol::cloud_catalog::advertises_own_models(harness)
        .then(|| super::agent::agent_key(harness))
        .flatten()
}

impl TaskContext {
    pub(super) fn report_advertised_models(
        &self,
        selected: HarnessId,
        harness: Arc<dyn zuse_providers::Harness>,
    ) {
        let Some(agent) = agent_key(selected) else {
            return;
        };
        if self.advertised_reported.swap(true, Ordering::SeqCst) {
            return;
        }
        let reported = self.advertised_reported.clone();
        let authority = self.authority.clone();
        let updates = self.updates.clone();
        tokio::spawn(async move {
            tokio::time::sleep(AFTER_TURN).await;
            let report =
                match tokio::time::timeout(DISCOVERY_LIMIT, harness.model_catalog(false)).await {
                    Ok(Ok(catalog)) => AdvertisedModels {
                        agent: agent.into(),
                        models: catalog.models,
                    },
                    _ => {
                        reported.store(false, Ordering::SeqCst);
                        return;
                    }
                };
            if !report.valid() {
                return;
            }
            let boot = updates.borrow().clone();
            if let Err(error) = authority
                .post(
                    &boot.workspace_id,
                    &["runtime", "agent-models"],
                    &boot.runtime_credential,
                    &serde_json::to_value(&report).unwrap_or_default(),
                )
                .await
            {
                tracing::debug!(%error, agent, "advertised models not recorded");
                reported.store(false, Ordering::SeqCst);
            }
        });
    }
}
