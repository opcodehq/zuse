//! Scoped agent operations admitted by the cloud authority.
use serde::{Deserialize, Serialize};
pub const METHOD: &str = "CloudOrchestration";
pub const VERSION: u32 = 1;
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    pub workspace_id: String,
    pub action: Action,
}
impl Request {
    pub fn is_mutation(&self) -> bool {
        matches!(
            self.action,
            Action::Submit { .. } | Action::CreateThread { .. }
        )
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Action {
    Context,
    #[serde(rename_all = "camelCase")]
    Discover {
        after_workspace_id: Option<String>,
    },
    /// Start a fresh cloud computer using the source project and execution policy.
    #[serde(rename_all = "camelCase")]
    CreateThread {
        request_id: String,
        prompt: String,
        branch: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Sessions {
        after_created_at: Option<i64>,
        after_session_id: Option<String>,
    },
    Submit {
        request: crate::cloud_task_commands::Request,
    },
    #[serde(rename_all = "camelCase")]
    Status {
        command_id: String,
    },
    #[serde(rename_all = "camelCase")]
    Queue {
        session_id: String,
    },
    #[serde(rename_all = "camelCase")]
    Transcript {
        session_id: String,
        epoch: Option<String>,
        version: Option<String>,
        before_sequence: Option<String>,
    },
}
