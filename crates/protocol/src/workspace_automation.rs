//! Shared workspace automation configuration. Provider secrets never enter this contract.
use serde::{Deserialize, Serialize};
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AutomationDefinition {
    pub name: String,
    pub trigger: AutomationTrigger,
    pub task: crate::cloud::CloudWorkspaceCreateRequest,
    pub enabled: bool,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum AutomationTrigger {
    OnDemand,
    Cron { expression: String },
    Event { name: String },
    Slack { team: String, channel: String },
    Linear { organization: String, team: String },
}
