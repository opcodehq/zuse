//! Account discovery grants choices, not proof that this computer can execute them.
use super::*;
use crate::runtime_releases::Version;
use zuse_protocol::cloud_catalog::CloudAgentModels;

// Conservative Astra rollout floor: verified by the staging CLI certification.
const ASTRA_MIN_CODEX: &str = "0.177.3";

// Only apply this floor to Codex-backed models.
// Only gate known CLI dependencies. Native chatgpt/* runs don't invoke Codex.
fn minimum(harness: HarnessId, model: &str) -> Option<&'static str> {
    match (harness, model) {
        (HarnessId::Codex, "gpt-6.3-astra") => Some(ASTRA_MIN_CODEX),
        _ => None,
    }
}

#[derive(Default)]
pub(in crate::runtime::task_commands) struct CliSupport {
    codex: Option<Version>,
}

impl CliSupport {
    #[cfg(test)]
    fn from_release(release: &Value) -> Self {
        let codex = release["harnesses"]
            .as_array()
            .and_then(|entries| entries.iter().find(|entry| entry["agent"] == "codex"))
            .and_then(|entry| entry["version"].as_str())
            .and_then(Version::parse);
        Self { codex }
    }

    // Never use an offer or channel target: adoption may have failed or rolled back.
    async fn reported(tx: &mut Transaction<'_, Postgres>, id: &str) -> Result<Self, ApiError> {
        let version: Option<String> = sqlx::query_scalar(
            "SELECT version FROM zuse_rust_harness_bindings WHERE workspace_id=$1 AND agent='codex'",
        )
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?;
        Ok(Self {
            codex: version.as_deref().and_then(Version::parse),
        })
    }

    pub(super) async fn for_picker(
        tx: &mut Transaction<'_, Postgres>,
        id: &str,
        policy: &Policy,
        discovered: &[(String, Vec<Model>)],
    ) -> Result<Self, ApiError> {
        let gated = |m: &Model| minimum(HarnessId::Codex, &m.id).is_some();
        if std::iter::once(&policy.catalog)
            .chain(policy.catalogs.values())
            .any(|c| c.id == HarnessId::Codex && c.models.iter().any(gated))
            || discovered
                .iter()
                .any(|(agent, models)| agent == "codex" && models.iter().any(gated))
        {
            return Self::reported(tx, id).await;
        }
        Ok(Self::default())
    }

    pub(super) fn allows(&self, harness: HarnessId, model: &str) -> bool {
        let Some(floor) = minimum(harness, model) else {
            return true;
        };
        self.codex
            .as_ref()
            .is_none_or(|v| Version::parse(floor).is_some_and(|min| v >= &min))
    }

    pub(super) fn filter(&self, catalog: &mut CloudAgentModels) {
        let harness = catalog.id;
        catalog.models.retain(|m| self.allows(harness, &m.id));
        if !self.allows(harness, &catalog.default_model) {
            catalog.default_model = catalog
                .models
                .first()
                .map(|m| m.id.clone())
                .unwrap_or_default();
        }
    }

    fn require(&self, harness: HarnessId, model: &str) -> Result<(), ApiError> {
        if !self.allows(harness, model) {
            return Err(error(
                zuse_protocol::cloud_runtime_updates::CODEX_UPDATE_REQUIRED,
            ));
        }
        Ok(())
    }
}

pub(in crate::runtime::task_commands) async fn require_run(
    tx: &mut Transaction<'_, Postgres>,
    id: &str,
    harness: HarnessId,
    model: &str,
) -> Result<(), ApiError> {
    if minimum(harness, model).is_some() {
        let support = CliSupport::reported(tx, id).await?;
        if !support.allows(harness, model)
            && crate::runtime::harness_updates::exhausted(tx, id, agents::agent(&harness))
                .await?
                .is_some()
        {
            // Reuse the desktop's queued Update computer action.
            return Err(ApiError::conflict(
                zuse_protocol::cloud_runtime_updates::RUNTIME_UPDATE_UNAVAILABLE,
            ));
        }
        if !support.allows(harness, model) {
            // Wait only this unsupported turn; all other messages keep running
            // on the current CLI. The durable queue retries after adoption.
            let pending: Option<String> = sqlx::query_scalar(
                "SELECT b.version FROM zuse_rust_harness_updates u JOIN zuse_rust_harness_bundles b ON b.sha256=u.target_sha256 WHERE u.workspace_id=$1 AND u.agent='codex' AND u.state='offered' AND b.state<>'retired'"
            ).bind(id).fetch_optional(&mut **tx).await?;
            let target = CliSupport {
                codex: pending.as_deref().and_then(Version::parse),
            };
            if pending.is_some() && target.codex.is_some() && target.allows(harness, model) {
                return Err(ApiError::conflict(
                    zuse_protocol::cloud_runtime_updates::CODEX_UPDATING,
                ));
            }
        }
        support.require(harness, model)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const ASTRA: &str = "gpt-6.3-astra";

    fn policy() -> Policy {
        serde_json::from_value(json!({
            "agent":"codex", "runtimeMode":"approval-required", "initialModel":ASTRA,
            "modelOptions":{}, "catalog":{"id":"codex", "name":"Codex", "defaultModel":"old",
            "models":[{"id":"old","label":"Old"}]}
        }))
        .unwrap()
    }

    fn release(version: &str) -> Value {
        json!({"harnesses":[{"agent":"claude","version":"2.1.314"},{"agent":"codex","version":version}]})
    }

    #[test]
    fn discovery_and_cached_picker_follow_the_computer_even_after_rollback() {
        let mut policy = policy();
        let old = CliSupport::from_release(&release("0.166.0"));
        let new = CliSupport::from_release(&release("0.177.3"));
        let discovered: Model =
            serde_json::from_value(json!({"id":ASTRA,"label":"Astra"})).unwrap();
        assert!(!policy.extend_models("codex", vec![discovered.clone()], &old));
        assert!(policy.extend_models("codex", vec![discovered], &new));
        policy.catalog.default_model = ASTRA.into();
        let filtered = policy.picker_catalog(&old);
        assert_eq!(filtered.providers[0].default_model, "old");
        assert!(filtered.providers[0].resolve_model(ASTRA).is_none());
        assert!(
            policy.picker_catalog(&new).providers[0]
                .resolve_model(ASTRA)
                .is_some()
        );
        assert_eq!(
            old.require(HarnessId::Codex, ASTRA).unwrap_err().code,
            "cloud_task_codex_update_required"
        );
        policy.catalog.models.remove(0);
        assert_eq!(policy.picker_catalog(&old).providers.len(), 1);
    }

    #[test]
    fn creation_and_runs_only_gate_known_cli_dependencies() {
        let unknown = CliSupport::default();
        assert!(unknown.allows(HarnessId::Codex, ASTRA));
        assert!(unknown.allows(HarnessId::Codex, "future"));
        assert!(unknown.allows(HarnessId::Grok, ASTRA));
        assert!(unknown.allows(HarnessId::Zuse, "chatgpt/gpt-6.3-astra"));
    }
}
