//! Installed harness authority belongs to the guest; model ids can evolve live.
use super::*;
use std::collections::BTreeMap;
use zuse_protocol::{HarnessId, cloud_catalog::CloudAgentModels};

pub(in crate::runtime) fn agent(harness: &HarnessId) -> Option<&'static str> {
    match harness {
        HarnessId::Zuse => Some("zuse"),
        HarnessId::ClaudeCode => Some("claude"),
        HarnessId::Codex => Some("codex"),
        HarnessId::Grok => Some("grok"),
        HarnessId::Antigravity => Some("antigravity"),
        HarnessId::Zuse => Some("zuse"),
        // The stand-in agent the guest acceptance tests run a real runtime with.
        #[cfg(feature = "runtime-acceptance")]
        HarnessId::Mock => Some("mock"),
        _ => None,
    }
}

/// The agent key whose credential a turn spends: `zuse` for credits, else
/// the paying agent's connection key.
pub(in crate::runtime) fn payer_agent(
    billing: zuse_protocol::cloud_launch::Billing,
) -> Option<&'static str> {
    match billing.agent() {
        None => Some("zuse"),
        Some(agent) => self::agent(&agent),
    }
}

pub(super) fn installed_catalogs(
    release: &Value,
) -> Result<BTreeMap<String, CloudAgentModels>, ApiError> {
    // An old image may contain three executables but its registry starts only one.
    // Only the exact guest's implementation receipt enables cross-agent admission.
    if release["manifest"]["commandAdmission"]["managedAgentVersion"] != 1 {
        return Ok(BTreeMap::new());
    }
    let mut catalogs = BTreeMap::new();
    for native in release["harnesses"]
        .as_array()
        .ok_or_else(|| error("cloud_task_model_catalog_missing"))?
    {
        let catalog: CloudAgentModels = serde_json::from_value(native["catalog"].clone())
            .map_err(|_| error("cloud_task_model_catalog_missing"))?;
        let name = agent(&catalog.id).ok_or_else(|| error("cloud_task_agent_not_installed"))?;
        if native["agent"] != name
            || catalog.models.is_empty()
            || catalogs.insert(name.into(), catalog).is_some()
        {
            return Err(error("cloud_task_model_catalog_missing"));
        }
    }
    Ok(catalogs)
}

pub(super) fn policy_catalogs(
    config: &Value,
    release: &Value,
    agent: &str,
) -> Result<(CloudAgentModels, BTreeMap<String, CloudAgentModels>), ApiError> {
    let mut catalogs = installed_catalogs(release)?;
    if let Some(credits) = sealed_credits(config)? {
        catalogs.insert("zuse".into(), credits);
    }
    let advertised = sealed_advertised(config);
    for (key, models) in &advertised {
        if let Some(catalog) = catalogs.get_mut(key) {
            catalog.merge_discovered(models.clone());
        }
    }
    let mut catalog = match catalogs.get(agent) {
        Some(catalog) => catalog.clone(),
        None => {
            let native = release["harnesses"]
                .as_array()
                .and_then(|v| v.iter().find(|v| v["agent"] == agent))
                .ok_or_else(|| error("cloud_task_model_catalog_missing"))?;
            serde_json::from_value(native["catalog"].clone())
                .map_err(|_| error("cloud_task_model_catalog_missing"))?
        }
    };
    if let Some(models) = advertised.get(agent) {
        catalog.merge_discovered(models.clone());
    }
    Ok((catalog, catalogs))
}

/// The models an agent advertised on the account's computer when this one
/// was created (`advertisedAgentModels`, sealed from the connection's last
/// report), so a chat launched on one of them seals its real name and levels.
/// An unreadable or invalid entry is ignored: the curated list still applies.
fn sealed_advertised(config: &Value) -> BTreeMap<String, Vec<zuse_protocol::Model>> {
    config
        .get("advertisedAgentModels")
        .and_then(Value::as_object)
        .map(|sealed| {
            sealed
                .iter()
                .filter_map(|(agent, models)| {
                    let report = zuse_protocol::cloud_catalog::AdvertisedModels {
                        agent: agent.clone(),
                        models: serde_json::from_value(models.clone()).ok()?,
                    };
                    report.valid().then_some((report.agent, report.models))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The credit models the server sealed into this computer at creation
/// (`managedInferenceCatalog`), if any.
fn sealed_credits(config: &Value) -> Result<Option<CloudAgentModels>, ApiError> {
    config
        .get("managedInferenceCatalog")
        .filter(|credits| !credits.is_null())
        .map(|credits| {
            serde_json::from_value(credits.clone())
                .map_err(|_| error("cloud_task_model_catalog_missing"))
        })
        .transpose()
}

/// Append `extra`'s models that `catalog` lacks; whether any were added.
fn add_missing(catalog: &mut CloudAgentModels, extra: &[zuse_protocol::Model]) -> bool {
    let before = catalog.models.len();
    for model in extra {
        if !catalog.models.iter().any(|m| m.id == model.id) {
            catalog.models.push(model.clone());
        }
    }
    catalog.models.len() != before
}

impl Policy {
    /// Keep the computer's sealed credit models on its Zuse catalog. A chat
    /// launched on a subscription model (`chatgpt/…`, `supergrok/…`) runs in
    /// the same Zuse harness as credits, so its credit models stay offered
    /// and admissible beside the subscription ones. Repairs policies sealed
    /// before native launches kept them. Whether anything was added.
    pub(in crate::runtime) fn keep_sealed_credits(&mut self, config: &Value) -> bool {
        let Ok(Some(credits)) = sealed_credits(config) else {
            return false;
        };
        let mut changed = false;
        if self.catalog.id == HarnessId::Zuse {
            changed |= add_missing(&mut self.catalog, &credits.models);
        }
        if let Some(zuse) = self.catalogs.get_mut("zuse") {
            changed |= add_missing(zuse, &credits.models);
        }
        changed
    }
}

pub(super) fn policy_connection(
    config: &Value,
    agent: &str,
    key: &str,
) -> Result<Option<String>, ApiError> {
    if agent == "zuse" {
        return Ok(None);
    }
    required(config, key).map(|value| Some(value.to_owned()))
}

impl Policy {
    pub(in crate::runtime) fn catalog_for(
        &self,
        harness: &HarnessId,
    ) -> Result<&CloudAgentModels, ApiError> {
        if self.catalog.id == *harness {
            return Ok(&self.catalog);
        }
        let name = agent(harness).ok_or_else(|| error("cloud_task_agent_not_installed"))?;
        self.catalogs
            .get(name)
            .filter(|catalog| catalog.id == *harness)
            .ok_or_else(|| error("workspace_agent_switch_update_required"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn catalog(id: HarnessId) -> CloudAgentModels {
        serde_json::from_value(json!({"id":id,"name":"fixture","defaultModel":"fixture-model","models":[{"id":"fixture-model","label":"Fixture","reasoningLevels":[]}]})).unwrap()
    }
    #[test]
    fn credit_launch_policy_uses_the_server_catalog_without_a_connection() {
        let credits = json!({"id":"zuse","name":"Zuse","defaultModel":"","models":[{"id":"managed/fixture","label":"Fixture"}]});
        let config = json!({"agent":"zuse","managedInferenceCatalog":credits});
        let release = json!({"harnesses":[]});
        let (catalog, catalogs) = policy_catalogs(&config, &release, "zuse").unwrap();
        assert_eq!(catalog.id, HarnessId::Zuse);
        assert_eq!(
            catalog.resolve_model("managed/fixture").unwrap().id,
            "managed/fixture"
        );
        assert_eq!(catalogs.len(), 1);
        assert!(
            policy_connection(&config, "zuse", "agentConnectionId")
                .unwrap()
                .is_none()
        );
        assert!(policy_connection(&config, "codex", "agentConnectionId").is_err());
    }

    /// A chat launched on a model the account's agy advertised (and the base
    /// lacks) seals that model's real name and levels, never a raw id.
    #[test]
    fn a_launch_on_an_advertised_model_seals_its_real_row() {
        let curated: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../infra/cloud/managed-base-antigravity-catalog.json"
        ))
        .unwrap();
        let release = json!({"manifest":{"commandAdmission":{"managedAgentVersion":1}},
            "harnesses":[{"agent":"antigravity","catalog":curated}]});
        let local = crate::connections::advertised::local_antigravity_list();
        let config = json!({"agent":"antigravity","advertisedAgentModels":{"antigravity":local}});
        let (catalog, catalogs) = policy_catalogs(&config, &release, "antigravity").unwrap();
        let neon = catalog.resolve_model("gemini-4-neon").unwrap();
        assert_eq!(neon.label, "Gemini 4 Neon");
        assert_eq!(
            neon.reasoning_levels,
            [
                zuse_protocol::ReasoningLevel::Low,
                zuse_protocol::ReasoningLevel::High
            ]
        );
        assert!(
            catalogs["antigravity"]
                .resolve_model("gemini-4-neon")
                .is_some()
        );
        // An invalid sealed list is ignored: the curated list still applies.
        let config = json!({"agent":"antigravity","advertisedAgentModels":{"antigravity":[{"id":"--x","label":"x"}]}});
        let (catalog, _) = policy_catalogs(&config, &release, "antigravity").unwrap();
        assert_eq!(catalog.models.len(), 2);
    }

    #[test]
    fn old_guest_keeps_its_single_agent_policy() {
        let release = json!({"manifest":{"commandAdmission":{"version":1}},"harnesses":[{"agent":"codex","catalog":catalog(HarnessId::Codex)}]});
        assert!(installed_catalogs(&release).unwrap().is_empty());
    }
}

/// Keep credential-provider catalogs for legacy chats/grants, adding a native
/// execution catalog only for an explicitly qualified native launch.
pub(super) fn native_launch_catalogs(
    catalog: &mut CloudAgentModels,
    catalogs: &mut BTreeMap<String, CloudAgentModels>,
    configured: &str,
    model: &str,
) -> Result<(), ApiError> {
    let Some(provider) = zuse_protocol::cloud_catalog::native_provider(model) else {
        return Ok(());
    };
    if provider != configured {
        return Err(error("cloud_task_agent_not_installed"));
    }
    catalogs
        .entry(provider.into())
        .or_insert_with(|| catalog.clone());
    let native = zuse_protocol::cloud_catalog::native_catalog(catalog.clone(), provider);
    let mut merged = native.clone();
    // Credits sealed for this computer share the Zuse harness: keep them.
    let credits: Vec<_> = catalogs
        .get("zuse")
        .into_iter()
        .flat_map(|zuse| zuse.models.iter())
        .filter(|m| zuse_protocol::cloud_launch::is_credit_model(&m.id))
        .cloned()
        .collect();
    for (name, base) in catalogs
        .iter()
        .filter(|(name, _)| matches!(name.as_str(), "codex" | "grok"))
    {
        for model in zuse_protocol::cloud_catalog::native_catalog(base.clone(), name).models {
            if !merged.models.iter().any(|m| m.id == model.id) {
                merged.models.push(model);
            }
        }
    }
    add_missing(&mut merged, &credits);
    *catalog = merged.clone();
    catalogs.insert("zuse".into(), merged);
    Ok(())
}

#[cfg(test)]
mod native_tests {
    use super::*;
    #[test]
    fn native_launch_changes_executor_and_preserves_grant_provider() {
        let mut catalog: CloudAgentModels=serde_json::from_value(json!({"id":"codex","name":"Codex","defaultModel":"old","models":[{"id":"old","label":"Old"}]})).unwrap();
        let mut catalogs = BTreeMap::new();
        native_launch_catalogs(&mut catalog, &mut catalogs, "codex", "chatgpt/future").unwrap();
        assert_eq!(catalog.id, HarnessId::Zuse);
        assert_eq!(catalogs["codex"].id, HarnessId::Codex);
        assert_eq!(catalogs["zuse"].id, HarnessId::Zuse);
        assert_eq!(catalog.default_model, "chatgpt/old");
        assert!(
            native_launch_catalogs(&mut catalog, &mut catalogs, "codex", "supergrok/future")
                .is_err()
        );
    }

    #[test]
    fn a_subscription_launch_keeps_the_computers_credit_models() {
        let credits = json!({"id":"zuse","name":"Zuse","defaultModel":"","models":[{"id":"managed/kimi","label":"Kimi"}]});
        let config = json!({"agent":"codex","managedInferenceCatalog":credits});
        let codex = json!({"id":"codex","name":"Codex","defaultModel":"gpt","models":[{"id":"gpt","label":"GPT"}]});
        let release = json!({"manifest":{"commandAdmission":{"managedAgentVersion":1}},
            "harnesses":[{"agent":"codex","catalog":codex}]});
        let (mut catalog, mut catalogs) = policy_catalogs(&config, &release, "codex").unwrap();
        native_launch_catalogs(&mut catalog, &mut catalogs, "codex", "chatgpt/gpt").unwrap();
        let ids = |c: &CloudAgentModels| c.models.iter().map(|m| m.id.clone()).collect::<Vec<_>>();
        // Subscription models first, then the sealed credits, on both.
        assert_eq!(ids(&catalog), ["chatgpt/gpt", "managed/kimi"]);
        assert_eq!(ids(&catalogs["zuse"]), ["chatgpt/gpt", "managed/kimi"]);
        assert_eq!(catalog.default_model, "chatgpt/gpt");

        // A policy sealed before this fix gets them back, once.
        let mut policy: Policy = serde_json::from_value(json!({"agent":"codex",
            "connectionId":"c","connectionOwnerId":"owner","runtimeMode":"approval-required",
            "initialModel":"chatgpt/gpt","reasoning":null,"modelOptions":{},
            "catalog":{"id":"zuse","name":"Zuse","defaultModel":"chatgpt/gpt","models":[{"id":"chatgpt/gpt","label":"GPT"}]},
            "catalogs":{"codex":codex,"zuse":{"id":"zuse","name":"Zuse","defaultModel":"chatgpt/gpt","models":[{"id":"chatgpt/gpt","label":"GPT"}]}}}))
        .unwrap();
        assert!(policy.keep_sealed_credits(&config));
        assert_eq!(ids(&policy.catalog), ["chatgpt/gpt", "managed/kimi"]);
        assert_eq!(
            ids(&policy.catalogs["zuse"]),
            ["chatgpt/gpt", "managed/kimi"]
        );
        assert!(!policy.keep_sealed_credits(&config));
        // A computer sealed without credits is left alone.
        assert!(!policy.keep_sealed_credits(&json!({"agent":"codex"})));
    }
}

pub(in crate::runtime) async fn require_native_model_policy(
    tx: &mut Transaction<'_, Postgres>,
    workspace: &str,
    owner: &str,
    connection: &str,
    model: &str,
) -> Result<(), ApiError> {
    if workspace.starts_with("organization:")
        && !crate::routes::workspace_model_controls::model_allowed_on(
            &mut **tx,
            workspace,
            owner,
            connection,
            model.split_once('/').map(|(_, id)| id).unwrap_or(model),
        )
        .await?
    {
        return Err(ApiError::forbidden("workspace_model_not_allowed"));
    }
    Ok(())
}

impl Policy {
    pub(super) fn seal_initial_model(&mut self) -> Result<(), ApiError> {
        if self.catalog.resolve_model(&self.initial_model).is_some() {
            return Ok(());
        }
        if !zuse_protocol::cloud_catalog::valid_model_id(&self.initial_model) {
            return Err(error("cloud_task_model_not_installed"));
        }
        let mut model = self
            .catalog
            .models
            .first()
            .cloned()
            .ok_or_else(|| error("cloud_task_model_catalog_missing"))?;
        model.id = self.initial_model.clone();
        model.label = model.id.clone();
        self.catalog.models.push(model.clone());
        if let Some(catalog) = self
            .catalogs
            .get_mut(agent(&self.catalog.id).unwrap_or(&self.agent))
        {
            catalog.models.push(model);
        }
        Ok(())
    }
}
