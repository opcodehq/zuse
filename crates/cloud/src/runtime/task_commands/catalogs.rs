//! Per-computer catalogs. Only trusted selected-account discovery may extend a policy.
use super::*;
use crate::runtime::capabilities::RuntimeCapabilities;
use std::collections::BTreeMap;
use zuse_protocol::{
    HarnessId, Model,
    cloud_catalog::{CatalogUpdate, CloudAgentCatalog},
};

pub(in crate::runtime) mod cli;
use cli::CliSupport;

impl Policy {
    pub(super) fn installed_catalogs(
        &self,
    ) -> BTreeMap<String, zuse_protocol::cloud_catalog::CloudAgentModels> {
        let mut catalogs = self.catalogs.clone();
        let key = agents::agent(&self.catalog.id).unwrap_or(&self.agent);
        catalogs
            .entry(key.into())
            .or_insert_with(|| self.catalog.clone());
        // A computer refuses every message while any catalog it holds lacks a
        // valid default (`cloud_command_agent_catalog_invalid`). Live discovery
        // can produce one: subscription models merged into the credits-only
        // Zuse catalog, whose empty default is valid only while every model is
        // a credit model. Never send such a catalog; this also repairs saved
        // policies, so old runtimes keep working.
        for catalog in catalogs.values_mut() {
            if !catalog.has_models_and_valid_default()
                && let Some(first) = catalog.models.first()
            {
                catalog.default_model = first.id.clone();
            }
        }
        catalogs
    }
    fn picker_catalog(&self, support: &CliSupport) -> CloudAgentCatalog {
        CloudAgentCatalog {
            providers: self
                .installed_catalogs()
                .into_values()
                .filter(|c| {
                    self.catalog.id != HarnessId::Zuse
                        || !matches!(c.id, HarnessId::Codex | HarnessId::Grok)
                })
                .filter_map(|mut catalog| {
                    support.filter(&mut catalog);
                    (catalog.id == HarnessId::Codex || !catalog.models.is_empty())
                        .then_some(catalog)
                })
                .collect(),
        }
    }
    /// Everything this computer can run, for offers. Unlike the legacy
    /// picker catalog, a credit chat keeps its subscription agents.
    fn offer_catalog(&self, support: &CliSupport) -> CloudAgentCatalog {
        CloudAgentCatalog {
            providers: self
                .installed_catalogs()
                .into_values()
                .filter_map(|mut catalog| {
                    support.filter(&mut catalog);
                    (!catalog.models.is_empty()).then_some(catalog)
                })
                .collect(),
        }
    }
    fn extend_models(&mut self, provider: &str, models: Vec<Model>, support: &CliSupport) -> bool {
        let mut changed = false;
        for catalog in std::iter::once(&mut self.catalog).chain(self.catalogs.values_mut()) {
            if agents::agent(&catalog.id) == Some(provider) {
                let harness = catalog.id;
                changed |= catalog.merge_discovered(
                    models
                        .iter()
                        .filter(|m| support.allows(harness, &m.id))
                        .cloned()
                        .collect(),
                );
            } else if catalog.id == HarnessId::Zuse && matches!(provider, "codex" | "grok") {
                let mut source = catalog.clone();
                source.models = models.clone();
                changed |= catalog.merge_live(
                    zuse_protocol::cloud_catalog::native_catalog(source, provider).models,
                );
            }
        }
        changed
    }
}

impl RuntimeControl {
    /// `POST …/runtime/agent-models`: what the computer's signed-in agent
    /// advertises, kept for the connection this computer runs it with. Only
    /// the computer's own runtime may report, and only for a connection the
    /// computer is bound to; the list feeds pickers through `live_models`.
    pub(crate) async fn record_advertised_models(
        &self,
        id: &str,
        credential: &str,
        report: &zuse_protocol::cloud_catalog::AdvertisedModels,
        now: i64,
    ) -> Result<bool, ApiError> {
        if !report.valid() {
            return Err(ApiError::bad_request("invalid_advertised_models"));
        }
        let refusal = || ApiError::forbidden("advertised_models_binding_missing");
        let row: Value = sqlx::query_scalar(
            "SELECT to_jsonb(w) FROM api_cloud_workspaces w WHERE workspace_id=$1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(refusal)?;
        super::super::mailbox::runtime_auth(&row, credential, now)?;
        let config = &row["request_config"];
        let agent = report.agent.as_str();
        if config["agent"] != agent && config["agentConnectionBindings"].get(agent).is_none() {
            return Err(refusal());
        }
        let binding =
            super::super::grants::agents::selected(config, agent, required(&row, "account_id")?)?
                .ok_or_else(refusal)?;
        crate::connections::advertised::record(
            &self.pool,
            &binding.owner_id,
            &binding.connection_id,
            report,
        )
        .await
    }
    pub(in crate::runtime) fn catalog_update(policy: &Policy, revision: i64) -> CatalogUpdate {
        CatalogUpdate {
            version: 1,
            policy_revision: revision,
            catalogs: policy.installed_catalogs(),
        }
    }
    /// Read a task's own choices, optionally adding successful live discoveries.
    /// No server-wide/base catalog is substituted for an existing task policy.
    pub async fn task_model_catalog(
        &self,
        id: &str,
        access: &Access,
        now: i64,
    ) -> Result<Value, ApiError> {
        let fresh = self
            .scope_chat_actor(id, access, crate::access::ChatOperation::Read)
            .await?;
        let access = fresh.as_ref().map_or(access, |(access, _)| access);
        let mut tx = self.pool.begin().await?;
        let row = self.task_read_workspace_tx(&mut tx, id, access).await?;
        if fresh
            .as_ref()
            .is_some_and(|(_, policy)| !policy.matches(&row))
        {
            return Err(error("workspace_sharing_changed"));
        }
        let (policy, revision) = self.task_policy_tx(&mut tx, &row).await?;
        let support = CliSupport::for_picker(&mut tx, id, &policy, &[]).await?;
        tx.commit().await?;
        // Discovery asks the running runtime, so only its own record counts.
        let can_refresh = self.authorize_task_command_row(&row, access, true).is_ok()
            && RuntimeCapabilities::recorded(&row)
                .has(zuse_protocol::cloud_catalog::LIVE_CATALOG_CAPABILITY);
        let mut discovered = Vec::new();
        if can_refresh {
            if let Some(control) = &self.authority {
                let initial = if policy.agent == "claude-code" {
                    "claude"
                } else {
                    policy.agent.as_str()
                };
                for provider in ["codex", "grok", "claude", "antigravity"] {
                    if provider != initial
                        && row["request_config"]["agentConnectionBindings"]
                            .get(provider)
                            .is_none()
                    {
                        continue;
                    }
                    let Some(binding) = super::super::grants::agents::selected(
                        &row["request_config"],
                        provider,
                        &access.owner_id,
                    )?
                    else {
                        continue;
                    };
                    let (owner, connection) = (binding.owner_id, binding.connection_id);
                    let mut conn = self.pool.acquire().await?;
                    let member =
                        crate::connections::connection_member(&mut conn, &owner, &connection)
                            .await?;
                    drop(conn);
                    if !crate::connections::connection_usable(
                        &provider,
                        &owner,
                        member.as_deref(),
                        &access.owner_id,
                        &access.actor.account_id,
                    ) {
                        continue;
                    }
                    let result = tokio::time::timeout(
                        std::time::Duration::from_secs(3),
                        control.live_models(&owner, &connection, &provider),
                    )
                    .await;
                    if let Ok(Ok(Some(models))) = result {
                        discovered.push((provider.to_owned(), models));
                    }
                }
            }
        }
        if discovered.is_empty() {
            return Ok(
                json!({"workspaceId":id,"policyRevision":revision,"catalog":policy.picker_catalog(&support),"offerCatalog":policy.offer_catalog(&support)}),
            );
        }
        // Serialize with command admission and recheck permission after provider I/O.
        let fresh = self
            .scope_chat_actor(id, access, crate::access::ChatOperation::Read)
            .await?;
        let access = fresh.as_ref().map_or(access, |(access, _)| access);
        let mut tx = self.pool.begin().await?;
        let (current, _, _) = locked_workspace_with(&mut tx, id, WorkspaceLock::Command).await?;
        if fresh
            .as_ref()
            .is_some_and(|(_, policy)| !policy.matches(&current))
        {
            return Err(error("workspace_sharing_changed"));
        }
        self.authorize_task_command_row(&current, access, false)?;
        let (mut policy, mut revision) = self.task_policy_tx(&mut tx, &current).await?;
        let support = CliSupport::for_picker(&mut tx, id, &policy, &discovered).await?;
        let mut changed = false;
        if self
            .authorize_task_command_row(&current, access, true)
            .is_ok()
            && RuntimeCapabilities::recorded(&current)
                .has(zuse_protocol::cloud_catalog::LIVE_CATALOG_CAPABILITY)
            && current["request_config"]["agentConnectionBindings"]
                == row["request_config"]["agentConnectionBindings"]
        {
            for (provider, models) in discovered {
                changed |= policy.extend_models(&provider, models, &support);
            }
        }
        if changed {
            let previous = revision;
            revision = revision
                .checked_add(1)
                .filter(|r| *r <= 9_007_199_254_740_991)
                .ok_or_else(|| error("cloud_task_policy_invalid"))?;
            self.save_task_policy_tx(&mut tx, &current, &policy, previous, revision, now)
                .await?;
        }
        tx.commit().await?;
        Ok(
            json!({"workspaceId":id,"policyRevision":revision,"catalog":policy.picker_catalog(&support),"offerCatalog":policy.offer_catalog(&support)}),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn existing_picker_uses_its_policy_and_additive_discovery_keeps_agent_authority() {
        let support = CliSupport::default();
        let base = json!({"id":"codex","name":"Fixture","defaultModel":"old","models":[{"id":"old","label":"Certified"}]});
        let mut policy: Policy = serde_json::from_value(json!({"agent":"codex","connectionId":"c","connectionOwnerId":"owner","runtimeMode":"approval-required","initialModel":"old","reasoning":null,"modelOptions":{},"catalog":base})).unwrap();
        assert_eq!(policy.picker_catalog(&support).providers[0].models.len(), 1);
        let new: Model = serde_json::from_value(json!({"id":"future","label":"Future"})).unwrap();
        assert!(policy.extend_models("codex", vec![new.clone()], &support));
        assert!(!policy.extend_models("grok", vec![new], &support));
        let after = policy.picker_catalog(&support);
        assert_eq!(after.providers.len(), 1);
        assert_eq!(after.providers[0].models[1].id, "future");
        assert_eq!(after.providers[0].models[0].label, "Certified");
        assert_eq!(policy.installed_catalogs().len(), 1);
    }

    /// Prod 2026-12-21: an Antigravity chat's computer could only run the
    /// base's two curated models. What its agy advertises joins the policy
    /// in the local order, computers accept the update, and a picked row
    /// resolves (the computer maps row + level to agy's variant id).
    #[test]
    fn advertised_antigravity_models_join_the_policy_and_extend_the_computers_catalog() {
        let support = CliSupport::default();
        let curated: zuse_protocol::cloud_catalog::CloudAgentModels = serde_json::from_str(
            include_str!("../../../../../infra/cloud/managed-base-antigravity-catalog.json"),
        )
        .unwrap();
        let mut policy: Policy = serde_json::from_value(json!({"agent":"antigravity","connectionId":"g","connectionOwnerId":"owner","runtimeMode":"full-access","initialModel":"gemini-3.7-flash","reasoning":null,"modelOptions":{},"catalog":curated})).unwrap();
        let before = RuntimeControl::catalog_update(&policy, 1);
        let local = crate::connections::advertised::local_antigravity_list();
        assert!(policy.extend_models("antigravity", local.clone(), &support));
        assert!(!policy.extend_models("antigravity", local.clone(), &support));
        let after = RuntimeControl::catalog_update(&policy, 2);
        assert!(after.extends(&before), "computers accept it");
        let catalog = &after.catalogs["antigravity"];
        let ids: Vec<_> = catalog.models.iter().map(|m| m.id.as_str()).collect();
        let local_ids: Vec<_> = local.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, local_ids);
        let neon = catalog.resolve_model("gemini-4-neon").unwrap();
        assert_eq!(neon.label, "Gemini 4 Neon");
        assert!(neon.description.is_none(), "no New tag: local shows none");
        let offered = policy.offer_catalog(&support);
        assert!(
            offered.providers[0]
                .models
                .iter()
                .any(|m| m.id == "gemini-4-neon")
        );
    }

    /// Prod 2026-12-18 06:12Z: discovering Codex models for an account with
    /// credits merged `chatgpt/…` models into the Zuse credits catalog (empty
    /// default), and the computer refused every message after that.
    #[test]
    fn discovery_into_the_credits_catalog_never_sends_an_invalid_catalog() {
        let support = CliSupport::default();
        let codex = json!({"id":"codex","name":"Codex","defaultModel":"gpt-6.1-sol","models":[{"id":"gpt-6.1-sol","label":"Sol"}]});
        let credits = json!({"id":"zuse","name":"Zuse","defaultModel":"","models":[{"id":"managed/kimi-k3","label":"Kimi"}]});
        let mut policy: Policy = serde_json::from_value(json!({"agent":"codex","connectionId":"c","connectionOwnerId":"owner","runtimeMode":"approval-required","initialModel":"gpt-6.1-sol","reasoning":null,"modelOptions":{},"catalog":codex,"catalogs":{"zuse":credits}})).unwrap();
        assert!(
            policy
                .installed_catalogs()
                .values()
                .all(|c| c.has_models_and_valid_default())
        );
        let discovered: Model =
            serde_json::from_value(json!({"id":"gpt-6.3-astra","label":"Astra"})).unwrap();
        assert!(policy.extend_models("codex", vec![discovered], &support));
        // The saved Zuse catalog is now mixed with no default...
        assert!(!policy.catalogs["zuse"].has_models_and_valid_default());
        // ...but no computer ever receives it that way.
        let sent = RuntimeControl::catalog_update(&policy, 2).catalogs;
        assert!(sent.values().all(|c| c.has_models_and_valid_default()));
        assert_eq!(sent["zuse"].default_model, "managed/kimi-k3");
    }
}
