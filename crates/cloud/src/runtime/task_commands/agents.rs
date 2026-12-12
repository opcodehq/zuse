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
    *catalog = native;
    catalogs.insert("zuse".into(), merged);
    Ok(())
}

#[cfg(test)]
mod native_tests {
    use super::*;
    #[test]
    fn native_launch_changes_executor_and_preserves_grant_provider() {
        assert!(model_permitted(&json!(["future"]), "future"));
        assert!(!model_permitted(&json!(["allowed"]), "future"));
        let mut catalog: CloudAgentModels=serde_json::from_value(json!({"id":"codex","name":"Codex","defaultModel":"old","models":[{"id":"old","label":"Old"}]})).unwrap();
        let mut catalogs = BTreeMap::new();
        native_launch_catalogs(&mut catalog, &mut catalogs, "codex", "cloud/codex/future").unwrap();
        assert_eq!(catalog.id, HarnessId::Zuse);
        assert_eq!(catalogs["codex"].id, HarnessId::Codex);
        assert_eq!(catalogs["zuse"].id, HarnessId::Zuse);
        assert_eq!(catalog.default_model, "cloud/codex/old");
        assert!(
            native_launch_catalogs(&mut catalog, &mut catalogs, "codex", "cloud/grok/future")
                .is_err()
        );
    }
}

/// Native subscription turns retain workspace and connection model restrictions
/// even though the provider OAuth request itself runs on the guest.
pub(in crate::runtime) async fn require_native_model_policy(
    tx: &mut Transaction<'_, Postgres>,
    workspace: &str,
    owner: &str,
    connection: &str,
    model: &str,
) -> Result<(), ApiError> {
    let Some(org) = workspace.strip_prefix("organization:") else {
        return Ok(());
    };
    let raw = model
        .splitn(3, '/')
        .nth(2)
        .ok_or_else(|| error("cloud_task_model_required"))?;
    let (policy, preferences): (bool,bool) = sqlx::query_as("SELECT to_regclass('zuse_workspace_model_policy') IS NOT NULL,to_regclass('zuse_workspace_model_connection_preferences') IS NOT NULL").fetch_one(&mut **tx).await?;
    if policy {
        let row: Option<(bool,Value)> = sqlx::query_as("SELECT allow_personal_keys,allowed_models FROM zuse_workspace_model_policy WHERE organization_id=$1").bind(org).fetch_optional(&mut **tx).await?;
        if let Some((personal, allowed)) = row {
            if !model_permitted(&allowed, raw) {
                return Err(ApiError::forbidden("workspace_model_not_allowed"));
            }
            if !personal {
                let own_key: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cloud_agent_connections WHERE owner_id=$1 AND connection_id=$2 AND method='api-key' AND (owner_id<>$3 OR member_id IS NOT NULL))").bind(owner).bind(connection).bind(workspace).fetch_one(&mut **tx).await?;
                if own_key {
                    return Err(ApiError::forbidden("workspace_personal_keys_disabled"));
                }
            }
        }
    }
    if preferences {
        let allowed: Option<Value> = sqlx::query_scalar("SELECT allowed_models FROM zuse_workspace_model_connection_preferences WHERE owner_id=$1 AND connection_id=$2").bind(owner).bind(connection).fetch_optional(&mut **tx).await?;
        if allowed
            .as_ref()
            .is_some_and(|allowed| !model_permitted(allowed, raw))
        {
            return Err(ApiError::forbidden("workspace_model_not_allowed"));
        }
    }
    Ok(())
}
fn model_permitted(allowed: &Value, model: &str) -> bool {
    allowed
        .as_array()
        .is_none_or(|ids| ids.is_empty() || ids.iter().any(|id| id == model))
}
