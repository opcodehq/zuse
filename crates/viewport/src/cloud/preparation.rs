//! Authoritative preparation progress and actionable setup failures.
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepState {
    Pending,
    Running,
    Completed,
    Failed,
}
impl StepState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pending => "Waiting",
            Self::Running => "In progress",
            Self::Completed => "Done",
            Self::Failed => "Needs attention",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub key: &'static str,
    pub title: &'static str,
    pub state: StepState,
}
#[derive(Debug)]
pub struct Progress {
    pub steps: Vec<Step>,
    pub visible: bool,
    pub busy: bool,
    pub title: String,
    pub next: &'static str,
}
/// Connection diagnostics cannot replace the authoritative task lifecycle or
/// preparation receipts. They describe a different connection.
pub(crate) fn merge_status(task: &Value, connection: &Value) -> Value {
    let mut state = task.as_object().cloned().unwrap_or_default();
    if let Some(fields) = connection.as_object() {
        for (key, value) in fields {
            if matches!(
                key.as_str(),
                "state"
                    | "statusCode"
                    | "preparation"
                    | "startupPhase"
                    | "startupTimings"
                    | "runtimeIngressReady"
            ) && state.contains_key(key)
            {
                continue;
            }
            state.insert(key.clone(), value.clone());
        }
    }
    state.insert("connectionState".into(), connection["state"].clone());
    Value::Object(state)
}
/// Empty assistant placeholders and invisible dispatch metadata are not a
/// response. Correlate with this exact user message, never older history.
pub fn response_started(messages: &[zuse_model::SessionMessageEntry], message: &str) -> bool {
    let Some(index) = messages.iter().position(|entry| entry.id == message) else {
        return false;
    };
    messages[index + 1..]
        .iter()
        .take_while(|entry| entry.role != zuse_model::MessageRole::User)
        .any(|entry| {
            entry.role == zuse_model::MessageRole::Assistant
                && entry.parts.iter().any(|part| match part {
                    zuse_model::MessagePart::Text { text, .. }
                    | zuse_model::MessagePart::Reasoning { text, .. } => !text.trim().is_empty(),
                    zuse_model::MessagePart::AgentContext { .. } => false,
                    _ => true,
                })
        })
}
pub(crate) fn awaiting_response(
    session: &str,
    admissions: &[Value],
    messages: &[zuse_model::SessionMessageEntry],
    bridge: Option<&Value>,
) -> bool {
    admissions
        .iter()
        .chain(bridge.filter(|bridge| {
            !admissions
                .iter()
                .any(|row| row["commandId"] == bridge["commandId"])
        }))
        .any(|command| {
            command["sessionId"] == session
                && matches!(
                    command["executionState"].as_str(),
                    Some("accepted" | "queued" | "starting" | "running")
                )
                && command["messageId"]
                    .as_str()
                    .is_some_and(|message| !response_started(messages, message))
        })
}
/// Project only observed stage states. Unreported work remains pending, and
/// concurrent receipts stay concurrent rather than becoming a fictional order.
pub fn progress(status: &Value, awaiting_response: bool) -> Progress {
    let lifecycle = status["state"].as_str().unwrap_or_default();
    let phase = status["startupPhase"].as_str().unwrap_or_default();
    let inactive = matches!(
        lifecycle,
        "paused" | "pausing" | "archived" | "archiving" | "deleting" | "deleted"
    );
    let computer = if matches!(
        phase,
        "syncing-repository" | "repository-syncing" | "starting-agent" | "running"
    ) || lifecycle == "ready"
        || status["runtimeIngressReady"] == true
    {
        StepState::Completed
    } else if lifecycle == "failed" {
        StepState::Failed
    } else if !inactive {
        StepState::Running
    } else {
        StepState::Pending
    };
    let mut steps = vec![Step {
        key: "computer",
        title: if phase == "resuming" {
            "Resuming computer"
        } else {
            "Starting computer"
        },
        state: computer,
    }];
    for (key, title) in [
        ("repository", "Syncing repository"),
        ("environment", "Preparing environment"),
        ("credentials", "Preparing agent access"),
        ("agent", "Starting agent"),
    ] {
        let state = match status["preparation"][key]["state"].as_str() {
            Some("running") if lifecycle == "ready" => StepState::Pending,
            Some("running") => StepState::Running,
            Some("completed") => StepState::Completed,
            Some("failed") => StepState::Failed,
            _ if key == "repository"
                && status["startupTimings"]["repositoryReadyAt"].is_number() =>
            {
                StepState::Completed
            }
            _ if key == "repository"
                && lifecycle != "ready"
                && matches!(phase, "syncing-repository" | "repository-syncing") =>
            {
                StepState::Running
            }
            _ => StepState::Pending,
        };
        steps.push(Step { key, title, state });
    }
    let failure = issue(status["statusCode"].as_str().unwrap_or_default());
    let failed = lifecycle == "failed"
        || failure.is_some()
        || steps.iter().any(|s| s.state == StepState::Failed);
    let running: Vec<_> = steps
        .iter()
        .filter(|s| s.state == StepState::Running)
        .map(|s| s.title)
        .collect();
    let transport = if lifecycle == "ready" {
        status["connectionState"]
            .as_str()
            .filter(|state| matches!(*state, "connecting" | "reconnecting" | "blocked" | "failed"))
    } else {
        None
    };
    let visible = !inactive
        && (lifecycle != "ready"
            || failed
            || !running.is_empty()
            || awaiting_response
            || transport.is_some());
    let transport_failed = matches!(transport, Some("blocked" | "failed"));
    let busy = visible && !failed && lifecycle != "blocked" && !transport_failed;
    let title = if let Some(failure) = failure {
        failure.title.into()
    } else if failed {
        "Computer preparation needs attention".into()
    } else if transport_failed {
        "Computer connection needs attention".into()
    } else if transport.is_some() {
        "Reconnecting to computer".into()
    } else if !running.is_empty() {
        running.join(" · ")
    } else if awaiting_response {
        "Waiting for agent response".into()
    } else {
        "Waiting for computer preparation".into()
    };
    let next = if failed {
        "Review the failed step below. Your saved message will not be resent."
    } else if transport_failed {
        "Your work is saved. Review the connection details; no message has been resent."
    } else if transport.is_some() {
        "Your work is saved. Restoring the connection without resending your message."
    } else if lifecycle == "ready" && awaiting_response {
        "Your message is saved. Waiting for the agent to begin responding."
    } else {
        match steps
            .iter()
            .find(|step| step.key != "computer" && step.state == StepState::Pending)
            .map(|step| step.key)
        {
            Some("repository") => "Next: repository sync",
            Some("environment") => "Next: environment setup",
            Some("credentials") => "Next: prepare agent access",
            Some("agent") => "Next: start the coding agent",
            _ => "Waiting for the current preparation steps to finish",
        }
    };
    Progress {
        steps,
        visible,
        busy,
        title,
        next,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Recovery {
    Billing,
    Github,
    /// This person's own GitHub isn't linked: cloud chats push as them.
    GithubLink,
    Agent,
    Environment,
    Operator,
    /// The cloud computer could not reach GitHub; nothing to review.
    Network,
}
impl Recovery {
    pub(crate) fn label(self) -> Option<&'static str> {
        match self {
            Self::Billing => Some("Review compute access"),
            Self::Github => Some("Review GitHub access"),
            Self::GithubLink => Some("Link GitHub"),
            Self::Agent => Some("Reconnect coding agent"),
            Self::Environment => Some("Review environment"),
            Self::Operator | Self::Network => None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Issue {
    pub stage: &'static str,
    pub title: &'static str,
    pub detail: &'static str,
    pub recovery: Recovery,
}
impl Issue {
    pub(crate) fn detail_for_admission(self, admitted: bool) -> &'static str {
        if admitted {
            return self.detail;
        }
        match self.recovery {
            Recovery::Billing => {
                "Starting a computer requires active compute access or an explicit staging allowance. Your draft remains in this app; a task has not been confirmed."
            }
            Recovery::Github => {
                "Review GitHub authorization, repository access and the selected ref. Your draft remains in this app; a task has not been confirmed."
            }
            Recovery::GithubLink => {
                "Your cloud chats push and open pull requests as you. Link your GitHub to continue. Your draft remains in this app; a task has not been confirmed."
            }
            Recovery::Agent => {
                "Reconnect the selected coding agent in Cloud settings. Your draft remains in this app; a task has not been confirmed."
            }
            Recovery::Environment => {
                "Review the environment recipe and command output. Your draft remains in this app; a task has not been confirmed."
            }
            Recovery::Network => {
                "The cloud computer couldn't reach GitHub. Your draft remains in this app; a task has not been confirmed."
            }
            Recovery::Operator => {
                "An operator must correct the server configuration or staging allowance. Your draft remains in this app; a task has not been confirmed. Retrying a connection cannot repair missing configuration."
            }
        }
    }
}
/// A cloud chat's computer can't push because this person's GitHub isn't
/// linked. The desktop's computer menu says the same.
pub const GITHUB_LINK_TITLE: &str = "Link your GitHub account";
pub const GITHUB_LINK_DETAIL: &str = "Cloud chats push as you. Your message stays saved.";
/// Whether `code` means this person's own GitHub needs linking.
pub fn needs_github_link(code: &str) -> bool {
    issue(code).is_some_and(|issue| issue.recovery == Recovery::GithubLink)
}
pub(crate) fn issue(code: &str) -> Option<Issue> {
    let (stage, title, detail, recovery) = match code {
        "cloud_provider_rejected" => (
            "Computer starting",
            "Computer start was rejected",
            "Your task and message are saved. Open Computer to review access and retry the original start when authorized. No replacement computer or message was created.",
            Recovery::Operator,
        ),
        "cloud_computer_out_of_memory" => (
            "Computer stopped",
            "This computer ran out of memory",
            "It ran out of memory three times in ten minutes, so it was put to sleep. Your work is saved. Send a message to try again, or choose a larger computer.",
            Recovery::Operator,
        ),
        "agent_connection_refresh_uncertain" => (
            "Agent connecting",
            "Coding agent credential needs review",
            "The selected account's credential renewal could not be confirmed. Review that exact connection in Cloud settings before restarting the runtime. No message was replayed.",
            Recovery::Agent,
        ),
        "codex_memory_transport_recovery_required" => (
            "Agent reconnecting",
            "Coding agent needs recovery",
            "The retained agent connection could not be safely renewed. Your work is saved and no message was replayed. Open Computer and use Restart runtime when available; it restarts agent and terminal processes while keeping the repository.",
            Recovery::Operator,
        ),
        "cloud_entitlement_required" | "cloud_subscription_required" => (
            "Computer starting",
            "Compute access required",
            "This task is saved. Starting its computer requires an active compute subscription or an explicit staging allowance.",
            Recovery::Billing,
        ),
        "credential_preparation_failed"
        | "agent_connection_required"
        | "agent_connection_reconnect_required"
        | "codex-auth-reconnect-required"
        | "claude-auth-reconnect-required"
        | "grok-auth-reconnect-required" => (
            "Agent connecting",
            "Coding agent needs authorization",
            "Reconnect the account selected for this task in Cloud settings. The saved message will not be sent again by opening settings.",
            Recovery::Agent,
        ),
        // Nobody's identity to push as yet: linking it is the fix, unlike
        // repository access, which an admin changes on GitHub.
        "github_user_reconnect_required" | "github_user_connection_required" => (
            "Repository sync",
            GITHUB_LINK_TITLE,
            GITHUB_LINK_DETAIL,
            Recovery::GithubLink,
        ),
        "github_approval_required"
        | "github_organization_approval_required"
        | "github_user_authorization_required"
        | "github_authentication_required"
        | "repository_preparation_failed" => (
            "Repository sync",
            "Repository setup needs attention",
            "Review GitHub authorization, repository access and the selected ref. Your task and first message are saved.",
            Recovery::Github,
        ),
        "repository_network_unavailable" => (
            "Repository sync",
            "Couldn't reach GitHub from the cloud computer",
            "Network problem on the cloud computer, not a GitHub access problem. Retry restarts setup on the same computer; your task and messages are saved.",
            Recovery::Network,
        ),
        "agent_start_failed" => (
            "Starting agent",
            "Coding agent couldn't start",
            "The computer could not start this chat's coding agent. Your task and message are saved; start a new chat or change the agent or model, then try again.",
            Recovery::Operator,
        ),
        "environment_setup_failed" => (
            "Environment setup",
            "Environment setup failed",
            "Review the failed command and its output, then correct the environment recipe or timeout before retrying preparation.",
            Recovery::Environment,
        ),
        "cloud_retained_machine_missing" => (
            "Computer starting",
            "This computer no longer exists",
            "This computer no longer exists in Cloud, so it can't wake. Recreate it from the computer menu, or start a new chat. This conversation is saved.",
            Recovery::Operator,
        ),
        "staging_candidate_computer_limit" => (
            "Computer starting",
            "Staging computer limit reached",
            "Delete the existing staging test computer before starting another, or ask an operator to review the limit. This task is saved.",
            Recovery::Operator,
        ),
        "managed_base_unavailable"
        | "managed_base_unavailable_for_agent"
        | "cloud_restore_managed_base_required"
        | "managed_base_organization_runtime_required"
        | "managed_base_runtime_supervisor_required"
        | "staging_managed_base_candidate_expired"
        | "staging_managed_base_candidate_fenced" => (
            "Computer starting",
            "Server environment setup required",
            "An operator must publish or renew a compatible managed environment for this provider and agent. Reconnecting cannot repair this configuration. Your task is saved.",
            Recovery::Operator,
        ),
        "cloud_provider_not_configured"
        | "cloud_provider_credentials_required"
        | "runtime_provider_auth_adapter_required"
        | "github_runtime_credentials_required"
        | "cloud_auth_authority_migration_required" => (
            "Computer starting",
            "Server configuration required",
            "An operator must configure the provider or credential integration before this computer can start. Your task is saved; retrying the connection will not fix missing configuration.",
            Recovery::Operator,
        ),
        "workspace_runtime_update_required"
        | "environment_runtime_update_required"
        | "cloud_project_runtime_update_required"
        | "workload_secret_runtime_update_required"
        | "cloud_launch_attachments_runtime_update_required"
        | "cloud_model_configuration_runtime_update_required"
        | "runtime_agent_unsupported" => (
            "Computer starting",
            "Managed runtime update required",
            "An operator must publish a compatible runtime for this task's selected features. Your task is saved. Reconnecting will not update its managed environment.",
            Recovery::Operator,
        ),
        _ => return None,
    };
    Some(Issue {
        stage,
        title,
        detail,
        recovery,
    })
}

#[cfg(test)]
mod github_link_tests {
    use super::*;

    #[test]
    fn an_unlinked_github_offers_to_link_it() {
        for code in [
            "github_user_reconnect_required",
            "github_user_connection_required",
        ] {
            let issue = issue(code).unwrap();
            assert_eq!(issue.title, GITHUB_LINK_TITLE);
            assert_eq!(issue.detail, GITHUB_LINK_DETAIL);
            assert_eq!(issue.recovery.label(), Some("Link GitHub"));
            assert!(needs_github_link(code));
        }
        let denied = issue("github_repository_access_denied");
        assert!(denied.is_none_or(|issue| issue.recovery != Recovery::GithubLink));
        assert!(!needs_github_link("repository_preparation_failed"));
        assert_eq!(
            progress(
                &serde_json::json!({"state":"failed","statusCode":"github_user_reconnect_required"}),
                false
            )
            .title,
            GITHUB_LINK_TITLE
        );
    }
}
