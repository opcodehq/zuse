//! Workspace lifecycle types shared by the engine and its clients.

use serde::{Deserialize, Serialize};

/// Protocol features are advertised explicitly because personal/integration
/// builds may share a semver with upstream while exposing a different RPC and
/// document surface.
pub mod capabilities {
    /// Attention preferences (Snooze/Settle) and the worker sidebar mode.
    pub const THREAD_ATTENTION_V1: &str = crate::attention::CAPABILITY;
    /// The host decodes durable composer references at the harness boundary.
    pub const COMPOSER_REFERENCES_V1: &str = "composer-references-v1";
    pub const MESSAGE_QUEUE_V1: &str = "message-queue-v1";
    pub const MESSAGE_QUEUE_ACTIONS_V1: &str = "message-queue-actions-v1";
    pub const MESSAGE_QUEUE_ATTACHMENTS_V1: &str = "message-queue-attachments-v1";
    pub const MESSAGE_QUEUE_CLEAN_ATTACHMENT_TEXT_V1: &str =
        "message-queue-clean-attachment-text-v1";
    pub const MESSAGE_QUEUE_EDIT_LEASE_V1: &str = "message-queue-edit-lease-v1";
    pub const CUSTOM_ACP_AGENTS_V1: &str = "custom-acp-agents-v1";
    pub const CHECKOUT_ARCHIVES_V1: &str = "checkout-archives-v1";
    pub const PR_WATCH_V1: &str = "pr-watch-v1";
    pub const HARNESS_UPDATES_V1: &str = "harness-updates-v1";
    /// The host creates a projectless chat's scratch folder
    /// (`crate::projectless`) when it runs; older hosts only know `~`.
    pub const PROJECTLESS_SCRATCH_V1: &str = "projectless-scratch-v1";
    /// The host answers Zuse slash commands (`SessionCommandPayload::ChatCommand`,
    /// `/mcp`) in the transcript. Older hosts skip the entry.
    pub const CHAT_COMMANDS_V1: &str = "chat-commands-v1";
    /// The host can receive a cloud chat (`handoff::MOVE_CLOUD_CHAT`).
    pub const CLOUD_HANDOFF_DESTINATION_V1: &str = "cloud-handoff-destination-v1";

    pub const CURRENT: &[&str] = &[
        crate::zappers::CAPABILITY,
        crate::zappers::legacy::CAPABILITY,
        THREAD_ATTENTION_V1,
        COMPOSER_REFERENCES_V1,
        MESSAGE_QUEUE_V1,
        MESSAGE_QUEUE_ACTIONS_V1,
        MESSAGE_QUEUE_ATTACHMENTS_V1,
        MESSAGE_QUEUE_CLEAN_ATTACHMENT_TEXT_V1,
        MESSAGE_QUEUE_EDIT_LEASE_V1,
        HARNESS_UPDATES_V1,
        PR_WATCH_V1,
        CHECKOUT_ARCHIVES_V1,
        CUSTOM_ACP_AGENTS_V1,
        PROJECTLESS_SCRATCH_V1,
        CHAT_COMMANDS_V1,
        CLOUD_HANDOFF_DESTINATION_V1,
        crate::voice::remote::CAPABILITY,
        crate::visual_session::CAPABILITY,
    ];

    pub fn current() -> Vec<String> {
        CURRENT.iter().map(|value| (*value).to_string()).collect()
    }
}

/// The fixed data boundary selected when an engine runtime is assembled.
///
/// Authentication can change while a runtime is alive, but its workspace scope
/// cannot. Switching scopes requires assembling a new runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkspaceScope {
    Local,
    Synced,
    Development,
}

/// Stable information about the engine runtime reached by a client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineInfo {
    pub device_id: String,
    pub workspace_scope: WorkspaceScope,
    /// SDK selected by the owning engine, absent on older versions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor_sdk_version: Option<String>,
    /// Supported protocol/document features. Missing on older engines.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
}

impl EngineInfo {
    pub fn supports(&self, capability: &str) -> bool {
        self.capabilities.iter().any(|value| value == capability)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_info_uses_camel_case_fields() {
        let info = EngineInfo {
            device_id: "device-1".into(),
            workspace_scope: WorkspaceScope::Local,
            cursor_sdk_version: Some("1.0.31".into()),
            capabilities: capabilities::current(),
        };
        assert_eq!(
            serde_json::to_value(&info).unwrap(),
            serde_json::json!({
                "deviceId": "device-1",
                "workspaceScope": "local",
                "cursorSdkVersion": "1.0.31",
                "capabilities": [
                    "zappers.v1",
                    "zots.v1",
                    "thread-attention.v1",
                    "composer-references-v1",
                    "message-queue-v1",
                    "message-queue-actions-v1",
                    "message-queue-attachments-v1",
                    "message-queue-clean-attachment-text-v1",
                    "message-queue-edit-lease-v1",
                    "harness-updates-v1",
                    "pr-watch-v1",
                    "checkout-archives-v1",
                    "custom-acp-agents-v1",
                    "projectless-scratch-v1",
                    "chat-commands-v1",
                    "cloud-handoff-destination-v1",
                    "voice-client-media-v1",
                    "visual-sessions-v1"
                ],
            })
        );
    }

    #[test]
    fn old_engine_info_defaults_to_no_capabilities() {
        let info: EngineInfo = serde_json::from_value(serde_json::json!({
            "deviceId": "old",
            "workspaceScope": "synced"
        }))
        .unwrap();
        assert!(info.capabilities.is_empty());
        assert!(info.cursor_sdk_version.is_none());
        assert!(!info.supports(capabilities::MESSAGE_QUEUE_V1));
        assert!(!info.supports(capabilities::COMPOSER_REFERENCES_V1));
    }
}
