//! Installed agent choices belong to the pinned guest, not a local CLI catalogue.
use super::*;
use std::collections::BTreeMap;
use zuse_protocol::{HarnessId, cloud_catalog::CloudAgentModels};

pub(in crate::runtime) fn agent(harness: &HarnessId) -> Option<&'static str> {
    match harness {
        HarnessId::ClaudeCode => Some("claude"),
        HarnessId::Codex => Some("codex"),
        HarnessId::Grok => Some("grok"),
        HarnessId::Antigravity => Some("antigravity"),
        HarnessId::Zuse => Some("zuse"),
        _ => None,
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
    if let Some(credits) = config.get("managedInferenceCatalog") {
        let credits: CloudAgentModels = serde_json::from_value(credits.clone())
            .map_err(|_| error("cloud_task_model_catalog_missing"))?;
        catalogs.insert("zuse".into(), credits);
    }
    let catalog = match catalogs.get(agent) {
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
    Ok((catalog, catalogs))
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

    #[test]
    fn old_guest_keeps_its_single_agent_policy() {
        let release = json!({"manifest":{"commandAdmission":{"version":1}},"harnesses":[{"agent":"codex","catalog":catalog(HarnessId::Codex)}]});
        assert!(installed_catalogs(&release).unwrap().is_empty());
    }
}
