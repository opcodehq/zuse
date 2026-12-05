//! Canonical API admission for server-admitted-v2 computers. Kept unadvertised
//! until producer, queue, runtime progress and asset contracts are certified.
use super::*;
use crate::access::Access;
use sqlx::Row;
use zuse_protocol::cloud_task_commands as wire;
mod admission;
pub use admission::Submit;
mod agents;
pub(super) mod dispatch;
mod drain;
pub(super) mod initial;
mod interrupt;
mod progress;
mod queue;
mod read;
mod sessions;
mod validation;
pub const MIGRATION: &str = include_str!("../../migrations/0026_task_command_admission.sql");
/// Runtime paths are resolved on the guest; this ciphertext persists the
/// selected task policy independently of expiring launch intents. Its access
/// mode follows the latest message; agent and catalogs are fixed.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Policy {
    pub agent: String,
    pub connection_id: String,
    pub connection_owner_id: String,
    pub runtime_mode: zuse_protocol::cloud::CloudRuntimeMode,
    pub initial_model: String,
    pub reasoning: Option<zuse_protocol::ReasoningLevel>,
    pub model_options: serde_json::Map<String, Value>,
    pub catalog: zuse_protocol::cloud_catalog::CloudAgentModels,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub catalogs:
        std::collections::BTreeMap<String, zuse_protocol::cloud_catalog::CloudAgentModels>,
}
fn error(code: &'static str) -> ApiError {
    ApiError::conflict(code)
}
/// The first model option that isn't an option id and choice `model`'s cloud
/// catalog offers, so a refusal can name it in the log.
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
fn context(owner: &str, id: &str, session: &str, kind: &str, key: &str) -> String {
    format!("task-command-v2:{owner}:{id}:{session}:{kind}:{key}")
}
pub(crate) fn command_mode(row: &Value) -> bool {
    row["request_config"]["commandDeliveryMode"] == wire::MODE
        && row["request_config"]["rustCommandAdmissionVersion"] == wire::VERSION
        && row["request_config"]["rustCommandMailboxEnabled"] == true
        && row["request_config"]["runtimeRpcProtocol"] == zuse_protocol::cloud_gateway::RUST_RPC
}
fn authorized_actor(access: &Access) -> Option<Value> {
    access.membership.as_ref().map(|m|json!({"subject":access.actor.account_id,"membershipId":m.id,"organizationId":m.organization_id,"role":m.role.slug}))
}

mod selection;

#[cfg(test)]
mod model_option_tests {
    use super::*;

    #[test]
    fn names_the_first_option_the_catalog_does_not_offer() {
        let catalog = crate::model_catalog::claude_code();
        let model = catalog.resolve_model("claude-opus-5-5").unwrap();
        let fast = model.options.iter().find(|o| o.id == "fastMode").unwrap();
        let on = fast.choices.last().unwrap().id.clone();
        let valid = json!({"fastMode": on}).as_object().unwrap().clone();
        assert_eq!(invalid_model_option(model, &valid), None);
        let local = json!({"fastMode": on, "zuseAgentAccount": "work"})
            .as_object()
            .unwrap()
            .clone();
        assert_eq!(
            invalid_model_option(model, &local),
            Some("zuseAgentAccount")
        );
        let unknown_choice = json!({"fastMode": "turbo"}).as_object().unwrap().clone();
        assert_eq!(
            invalid_model_option(model, &unknown_choice),
            Some("fastMode")
        );
        let not_text = json!({"fastMode": true}).as_object().unwrap().clone();
        assert_eq!(invalid_model_option(model, &not_text), Some("fastMode"));
    }
}
