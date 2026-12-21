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
        /// Sent under its pre-rename name: a server from before Zappers were
        /// renamed Interns refuses unknown fields.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            rename = "zapper",
            alias = "intern"
        )]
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
    /// Written under its pre-rename name: servers, runtimes and desktops from
    /// before Zappers were renamed Interns read only that.
    #[serde(rename = "zapperId", alias = "internId")]
    pub intern_id: String,
    pub coordinator_chat_id: String,
    pub worker_chat_id: String,
    pub name: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Servers, runtimes and desktops from before Zappers were renamed
    /// Interns read only the pre-rename names (and the server refuses unknown
    /// fields), so these go out under them; either name reads.
    #[test]
    fn intern_links_go_out_under_pre_rename_names() {
        let link = InternThread {
            intern_id: "seo".into(),
            coordinator_chat_id: "zapper-seo-0".into(),
            worker_chat_id: "zapper-worker-1".into(),
            name: "Audit".into(),
        };
        let action = serde_json::to_value(Action::CreateThread {
            request_id: "r".into(),
            prompt: "p".into(),
            branch: None,
            intern: Some(link.clone()),
        })
        .unwrap();
        assert_eq!(action["zapper"]["zapperId"], "seo");
        assert!(action.get("intern").is_none());
        let mut current = action.clone();
        let mut thread = current.as_object_mut().unwrap().remove("zapper").unwrap();
        let id = thread.as_object_mut().unwrap().remove("zapperId").unwrap();
        thread["internId"] = id;
        current["intern"] = thread;
        for wire in [action, current] {
            let Action::CreateThread { intern, .. } = serde_json::from_value(wire).unwrap() else {
                panic!("not a thread creation");
            };
            assert_eq!(intern, Some(link.clone()));
        }

        let slack: crate::slack::InternSlackRequest =
            serde_json::from_value(json!({"internId":"seo","request":{"action":"channels"}}))
                .unwrap();
        assert_eq!(serde_json::to_value(&slack).unwrap()["zapperId"], "seo");
        let discord: crate::discord::InternDiscordRequest =
            serde_json::from_value(json!({"zapperId":"seo","request":{"action":"channels"}}))
                .unwrap();
        assert_eq!(discord.intern_id.as_deref(), Some("seo"));
        assert_eq!(serde_json::to_value(&discord).unwrap()["zapperId"], "seo");
    }
}
