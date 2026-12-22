//! Resolve the selected managed harness from authenticated server policy.
use crate::mailbox::{reject, require};
use anyhow::Result;
use zuse_protocol::{HarnessId, RunRequest, cloud::CloudRuntimeBootstrap};

pub(super) fn agent_key(harness: HarnessId) -> Option<&'static str> {
    match harness {
        HarnessId::ClaudeCode => Some("claude"),
        HarnessId::Codex => Some("codex"),
        HarnessId::Grok => Some("grok"),
        HarnessId::Antigravity => Some("antigravity"),
        HarnessId::Zuse => Some("zuse"),
        _ => None,
    }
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
        Some("zuse") => HarnessId::Zuse,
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
        // Validate the selected catalog itself rather than failing every turn
        // when an unrelated catalog (e.g. credits-only `zuse`) has an empty
        // `default_model`.
        let catalog = catalogs
            .get(selected_key)
            .ok_or_else(|| reject("cloud_command_agent_changed"))?;
        require(
            agent_key(catalog.id) == Some(selected_key) && !catalog.models.is_empty(),
            "cloud_command_agent_catalog_invalid",
        )?;
        require(
            request
                .model
                .as_deref()
                .is_some_and(|model| catalog.resolve_model(model).is_some()),
            "cloud_command_model_changed",
        )?;
    } else {
        // A legacy guest/task with no sealed catalogue remains single-agent.
        require(selected == initial, "cloud_command_agent_changed")?;
    }
    if let Some(provider) = request
        .model
        .as_deref()
        .filter(|_| selected == HarnessId::Zuse)
        .and_then(zuse_protocol::cloud_catalog::native_provider)
    {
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
    fn sealed_models_require_an_authenticated_catalog_extension_and_keep_full_ids() {
        let mut boot = boot();
        let run = request(HarnessId::Codex, "future-provider-model");
        assert!(resolve(&boot, &run, |_| true).is_err());
        boot.extra.get_mut("managedAgentCatalogs").unwrap()["codex"]["models"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"future-provider-model","label":"New"}));
        assert_eq!(resolve(&boot, &run, |_| true).unwrap(), HarnessId::Codex);
        assert_eq!(run.model.as_deref(), Some("future-provider-model"));
        assert!(resolve(&boot, &run, |_| false).is_err());
        boot.extra.get_mut("managedAgentCatalogs").unwrap()["zuse"] =
            serde_json::to_value(zuse_protocol::cloud_catalog::native_catalog(
                catalog(HarnessId::Codex, "future-provider-model"),
                "codex",
            ))
            .unwrap();
        assert_eq!(
            resolve(
                &boot,
                &request(HarnessId::Zuse, "chatgpt/future-provider-model"),
                |_| true
            )
            .unwrap(),
            HarnessId::Zuse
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
    #[test]
    fn unrelated_catalog_with_empty_default_does_not_reject_valid_turn() {
        let mut boot = boot();
        // Credits-only zuse catalog intentionally has no default_model.
        boot.extra.get_mut("managedAgentCatalogs").unwrap()["zuse"] = json!({
            "id": "zuse",
            "name": "Zuse",
            "defaultModel": "",
            "models": [{"id": "managed/vendor/credit-model", "label": "Credit Model"}]
        });
        assert_eq!(
            resolve(&boot, &request(HarnessId::Codex, "codex-model"), |_| true).unwrap(),
            HarnessId::Codex
        );
        assert_eq!(
            resolve(
                &boot,
                &request(HarnessId::Zuse, "managed/vendor/credit-model"),
                |_| true
            )
            .unwrap(),
            HarnessId::Zuse
        );
    }
}
