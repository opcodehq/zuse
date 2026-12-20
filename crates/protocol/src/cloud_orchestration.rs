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
            Action::Submit { .. } | Action::CreateThread { .. } | Action::ArchiveThread { .. }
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
        /// An Intern's worker thread: report each finished turn to it.
        #[serde(default, skip_serializing_if = "Option::is_none", alias = "zapper")]
        intern: Option<InternThread>,
    },
    #[serde(rename_all = "camelCase")]
    ArchiveThread {
        request_id: String,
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

/// Who hears back when an Intern's worker thread finishes a turn: the server
/// posts a short report into `coordinator_chat_id` on the creating computer,
/// attributed to the worker, which wakes that computer if it sleeps.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InternThread {
    #[serde(alias = "zapperId")]
    pub intern_id: String,
    pub coordinator_chat_id: String,
    pub worker_chat_id: String,
    pub name: String,
}
