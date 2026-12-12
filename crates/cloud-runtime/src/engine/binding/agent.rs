//! Resolve the selected managed harness from authenticated server policy.
use crate::mailbox::{reject, require};
use anyhow::Result;
use zuse_protocol::{HarnessId, RunRequest, cloud::CloudRuntimeBootstrap};

fn agent_key(harness: HarnessId) -> Option<&'static str> {
    match harness {
        HarnessId::Zuse => Some("zuse"),
        HarnessId::ClaudeCode => Some("claude"),
        HarnessId::Codex => Some("codex"),
        HarnessId::Grok => Some("grok"),
        HarnessId::Antigravity => Some("antigravity"),
        _ => None,
    }
}

/// The authenticated command still runs with the requested id. This only asks
/// the platform updater to check whether a compatible CLI bundle is available.
pub(super) fn needs_tools_refresh(boot: &CloudRuntimeBootstrap, request: &RunRequest) -> bool {
    let (Some(harness), Some(model)) = (request.harness, request.model.as_deref()) else {
        return false;
    };
    if harness == HarnessId::Zuse {
        return false;
    }
    let Some(value) = boot.extra.get("managedAgentCatalogs") else {
        return false;
    };
    let Ok(catalogs) = serde_json::from_value::<
        std::collections::BTreeMap<String, zuse_protocol::cloud_catalog::CloudAgentModels>,
    >(value.clone()) else {
        return false;
    };
    agent_key(harness)
        .and_then(|key| catalogs.get(key))
        .is_some_and(|catalog| catalog.resolve_model(model).is_none())
}

pub(super) fn resolve(
    boot: &CloudRuntimeBootstrap,
    request: &RunRequest,
    installed: impl FnOnce(HarnessId) -> bool,
) -> Result<HarnessId> {
    let initial = match boot.extra.get("agent").and_then(serde_json::Value::as_str) {
        Some("claude" | "claude-code") => HarnessId::ClaudeCode,
        Some("codex") => HarnessId::Codex,
        Some("grok") => HarnessId::Grok,
        Some("antigravity") => HarnessId::Antigravity,
        _ => return Err(reject("cloud_command_agent_changed")),
    };
    let selected = request
        .harness
        .ok_or_else(|| reject("cloud_command_agent_changed"))?;
    let selected_key = agent_key(selected).ok_or_else(|| reject("cloud_command_agent_changed"))?;
    if let Some(value) = boot.extra.get("managedAgentCatalogs") {
        let catalogs: std::collections::BTreeMap<
            String,
            zuse_protocol::cloud_catalog::CloudAgentModels,
        > = serde_json::from_value(value.clone())
            .map_err(|_| reject("cloud_command_agent_catalog_invalid"))?;
        require(
            catalogs.contains_key(agent_key(initial).unwrap()),
            "cloud_command_agent_catalog_invalid",
        )?;
        for (key, catalog) in &catalogs {
            require(
                agent_key(catalog.id) == Some(key.as_str())
                    && !catalog.models.is_empty()
                    && catalog.resolve_model(&catalog.default_model).is_some(),
                "cloud_command_agent_catalog_invalid",
            )?;
        }
        let _catalog = catalogs
            .get(selected_key)
            .ok_or_else(|| reject("cloud_command_agent_changed"))?;
        require(
            request
                .model
                .as_deref()
                .is_some_and(|model| zuse_protocol::cloud_catalog::valid_model_id(model)),
            "cloud_command_model_changed",
        )?;
    } else {
        // A legacy guest/task with no sealed catalogue remains single-agent.
        require(selected == initial, "cloud_command_agent_changed")?;
    }
    if selected == HarnessId::Zuse {
        let provider = request
            .model
            .as_deref()
            .and_then(zuse_protocol::cloud_catalog::native_provider)
            .ok_or_else(|| reject("cloud_command_model_changed"))?;
        require(
            boot.extra
                .get("managedAgentCatalogs")
                .and_then(|c| c.get(provider))
                .is_some(),
            "cloud_command_agent_changed",
        )?;
    }
    // Resolve/check only the requested installed harness, never other credentials.
    require(installed(selected), "cloud_command_agent_not_installed")?;
    Ok(selected)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    use zuse_protocol::cloud_catalog::CloudAgentModels;
    fn catalog(id: HarnessId, model: &str) -> CloudAgentModels {
        serde_json::from_value(json!({"id":id,"name":"Controlled fixture","defaultModel":model,"models":[{"id":model,"label":"Controlled model"}]})).unwrap()
    }
    fn boot() -> CloudRuntimeBootstrap {
        serde_json::from_value(json!({"workspaceId":"task","zuseAccountId":"owner","chatId":"thread","initialSessionId":"session","runtimeCredential":"synthetic","runtimeGeneration":1,"gatewayEpoch":1,"runtimeCredentialExpiresAt":9999999999999i64,"gatewayUrl":"wss://fixture.invalid","gatewayProtocol":"fixture","sealedTranscriptKey":"synthetic","agent":"codex","managedAgentCatalogs":{"codex":catalog(HarnessId::Codex,"codex-model"),"claude":catalog(HarnessId::ClaudeCode,"claude-model"),"grok":catalog(HarnessId::Grok,"grok-model")}})).unwrap()
    }
    fn request(harness: HarnessId, model: &str) -> RunRequest {
        serde_json::from_value(json!({"prompt":"controlled","harness":harness,"model":model,"cwd":".","sandbox":"workspace-write"})).unwrap()
    }
    #[test]
    fn native_executor_keeps_provider_grants_and_never_requests_cli_update() {
        let mut boot = boot();
        boot.extra.get_mut("managedAgentCatalogs").unwrap()["zuse"] = serde_json::to_value(
            zuse_protocol::cloud_catalog::native_catalog(catalog(HarnessId::Codex, "old"), "codex"),
        )
        .unwrap();
        let run = request(HarnessId::Zuse, "cloud/codex/future");
        assert_eq!(resolve(&boot, &run, |_| true).unwrap(), HarnessId::Zuse);
        assert!(!needs_tools_refresh(&boot, &run));
        boot.extra
            .get_mut("managedAgentCatalogs")
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove("grok");
        assert!(
            resolve(
                &boot,
                &request(HarnessId::Zuse, "cloud/grok/future"),
                |_| true
            )
            .is_err()
        );
    }
    #[test]
    fn authenticated_new_model_passes_through_to_installed_harness() {
        let request = request(HarnessId::Codex, "future-provider-model");
        assert_eq!(
            resolve(&boot(), &request, |_| true).unwrap(),
            HarnessId::Codex
        );
        assert_eq!(request.model.as_deref(), Some("future-provider-model"));
        assert!(needs_tools_refresh(&boot(), &request));
        assert!(!needs_tools_refresh(
            &boot(),
            &super::tests::request(HarnessId::Codex, "codex-model")
        ));
        assert!(resolve(&boot(), &request, |_| false).is_err());
        assert!(
            resolve(
                &boot(),
                &super::tests::request(HarnessId::Codex, "bad model"),
                |_| true
            )
            .is_err()
        );
    }
    #[test]
    fn legacy_or_single_agent_catalog_does_not_expand_authority() {
        let mut boot = boot();
        boot.extra.remove("managedAgentCatalogs");
        assert_eq!(
            resolve(
                &boot,
                &request(HarnessId::Codex, "legacy-server-model"),
                |_| true
            )
            .unwrap(),
            HarnessId::Codex
        );
        assert!(
            resolve(
                &boot,
                &request(HarnessId::ClaudeCode, "claude-model"),
                |_| true
            )
            .is_err()
        );
        boot.extra.insert(
            "managedAgentCatalogs".into(),
            json!({"codex":catalog(HarnessId::Codex,"codex-model")}),
        );
        assert!(
            resolve(
                &boot,
                &request(HarnessId::ClaudeCode, "claude-model"),
                |_| true
            )
            .is_err()
        );
    }
}
