//! Canonical API admission for server-admitted-v2 computers. Kept unadvertised
//! until producer, queue, runtime progress and asset contracts are certified.
use super::messages::{Origin, transitions};
use super::*;
use crate::access::Access;
use sqlx::Row;
use zuse_protocol::cloud_task_commands as wire;
#[cfg(feature = "runtime-acceptance")]
mod acceptance;
mod admission;
pub(in crate::runtime) mod agents;
pub(in crate::runtime) mod catalogs;
pub(super) mod dispatch;
mod drain;
pub(super) mod initial;
mod interrupt;
pub(super) mod leftovers;
mod progress;
mod queue;
pub(in crate::runtime) use queue::STEER_WITH_FILES;
mod read;
mod sessions;
mod stopped;
pub(in crate::runtime) use sessions::{launch_config, launch_sandbox, session_config};
mod usage_resume;
pub(in crate::runtime) mod validation;
pub const MIGRATION: &str = include_str!("../../migrations/0026_task_command_admission.sql");
/// Runtime paths are resolved on the guest; this ciphertext persists the
/// selected task policy independently of expiring launch intents. Its access
/// mode follows the latest message; model catalogs can extend additively.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::runtime) struct Policy {
    pub agent: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connection_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub connection_owner_id: Option<String>,
    pub runtime_mode: zuse_protocol::cloud::CloudRuntimeMode,
    pub initial_model: String,
    pub reasoning: Option<zuse_protocol::ReasoningLevel>,
    pub model_options: serde_json::Map<String, Value>,
    pub catalog: zuse_protocol::cloud_catalog::CloudAgentModels,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub catalogs:
        std::collections::BTreeMap<String, zuse_protocol::cloud_catalog::CloudAgentModels>,
}
pub(in crate::runtime) fn error(code: &'static str) -> ApiError {
    ApiError::conflict(code)
}
/// The first model option that isn't an option id and choice `model`'s cloud
/// catalog offers, so a refusal can name it in the log.
/// Model options that only mean something on the sending device (its saved
/// account, its Claude proxy, its next-prompt suggestions setting). Desktops
/// send them with every turn; a cloud computer runs on the workspace's own
/// connections and settings, so they are dropped here instead of failing the
/// send. A picked cloud connection ([`zuse_protocol::cloud_account`]) shares
/// the account's name: whoever keeps it reads it before this.
const DEVICE_MODEL_OPTIONS: [&str; 3] = [
    zuse_protocol::AGENT_ACCOUNT_OPTION,
    zuse_protocol::CLAUDE_CONNECTION_OPTION,
    zuse_protocol::PROMPT_SUGGESTIONS_OPTION,
];
pub(crate) fn drop_device_model_options(options: &mut serde_json::Map<String, Value>) {
    for name in DEVICE_MODEL_OPTIONS {
        options.remove(name);
    }
}
/// Whether this computer offers a model with these choices: the same answer
/// for a message and for a pick.
pub(in crate::runtime) fn require_model<'a>(
    catalog: &'a zuse_protocol::cloud_catalog::CloudAgentModels,
    selected: &str,
    reasoning: Option<zuse_protocol::ReasoningLevel>,
    options: &serde_json::Map<String, Value>,
) -> Result<&'a zuse_protocol::Model, ApiError> {
    let model = catalog
        .resolve_model(selected)
        .ok_or_else(|| error("cloud_task_model_not_installed"))?;
    if reasoning.is_some_and(|r| !model.reasoning_levels.contains(&r)) {
        return Err(error("cloud_task_model_reasoning_invalid"));
    }
    if let Some(name) = invalid_model_option(model, options) {
        tracing::warn!(
            agent = ?catalog.id,
            model = %model.id,
            option = %name,
            "A model option the cloud catalog does not offer was refused"
        );
        return Err(error("cloud_task_model_option_invalid"));
    }
    Ok(model)
}
/// The agent and model a message names, as this computer offers them, and who
/// pays for the turn.
pub(in crate::runtime) struct Offered<'a> {
    pub harness: zuse_protocol::HarnessId,
    pub model: &'a zuse_protocol::Model,
    pub billing: zuse_protocol::cloud_launch::Billing,
    pub payer: &'static str,
}
/// Whether this computer offers the agent and model a message names. The
/// one answer for every message, however it is sent: asked when it is
/// accepted and again when it is sent.
pub(in crate::runtime) fn require_offered<'a>(
    policy: &'a Policy,
    harness: Option<zuse_protocol::HarnessId>,
    model: Option<&str>,
    reasoning: Option<zuse_protocol::ReasoningLevel>,
    options: &serde_json::Map<String, Value>,
) -> Result<Offered<'a>, ApiError> {
    let harness = harness.ok_or_else(|| error("cloud_task_agent_required"))?;
    let catalog = policy.catalog_for(&harness)?;
    let selected = model.ok_or_else(|| error("cloud_task_model_required"))?;
    let mut options = options.clone();
    drop_device_model_options(&mut options);
    let model = require_model(catalog, selected, reasoning, &options)?;
    let billing = zuse_protocol::cloud_launch::Billing::of(harness, selected)
        .ok_or_else(|| error("cloud_task_agent_not_installed"))?;
    let payer =
        agents::payer_agent(billing).ok_or_else(|| error("cloud_task_agent_not_installed"))?;
    Ok(Offered {
        harness,
        model,
        billing,
        payer,
    })
}
fn invalid_model_option<'a>(
    model: &zuse_protocol::Model,
    options: &'a serde_json::Map<String, Value>,
) -> Option<&'a str> {
    options
        .iter()
        .find(|(name, value)| {
            !value.as_str().is_some_and(|choice| {
                model.options.iter().any(|option| {
                    option.id == **name && option.choices.iter().any(|v| v.id == choice)
                })
            })
        })
        .map(|(name, _)| name.as_str())
}
pub(in crate::runtime) fn context(
    owner: &str,
    id: &str,
    session: &str,
    kind: &str,
    key: &str,
) -> String {
    format!("task-command-v2:{owner}:{id}:{session}:{kind}:{key}")
}
pub(crate) fn command_mode(row: &Value) -> bool {
    row["request_config"]["commandDeliveryMode"] == wire::MODE
        && row["request_config"]["rustCommandAdmissionVersion"] == wire::VERSION
        && row["request_config"]["rustCommandMailboxEnabled"] == true
        && row["request_config"]["runtimeRpcProtocol"] == zuse_protocol::cloud_gateway::RUST_RPC
}
pub(in crate::runtime) fn authorized_actor(access: &Access) -> Option<Value> {
    access
        .command_principal()
        .map(|principal| zuse_protocol::cloud_commands::CommandActor::Member(principal).to_value())
}

mod selection;

#[cfg(test)]
mod device_model_option_tests {
    use super::*;

    #[test]
    fn device_only_options_are_dropped_and_catalog_options_kept() {
        let mut options = serde_json::Map::new();
        options.insert(
            zuse_protocol::CLAUDE_CONNECTION_OPTION.into(),
            json!("direct"),
        );
        options.insert(zuse_protocol::AGENT_ACCOUNT_OPTION.into(), json!("acct-1"));
        // Sent as a bool by desktops since the next-prompt suggestions.
        options.insert(zuse_protocol::PROMPT_SUGGESTIONS_OPTION.into(), json!(true));
        options.insert("contextWindow".into(), json!("200k"));
        drop_device_model_options(&mut options);
        assert_eq!(options.len(), 1);
        assert_eq!(options["contextWindow"], json!("200k"));
    }
}
