//! Project automations, owned and executed by the project's host engine.
use crate::{
    ChatConfig,
    issue_tracker::{IssueTracker, IssueTrigger},
};
use serde::{Deserialize, Serialize};

pub const LIST: &str = "automation.list";
pub const GET: &str = "automation.get";
pub const SAVE: &str = "automation.save";
pub const DELETE: &str = "automation.delete";
pub const RUN: &str = "automation.run";
pub const RUNS: &str = "automation.runs";
pub const CANCEL: &str = "automation.cancel";
pub const DISPATCH: &str = "automation.dispatch";
pub const CAPABILITIES: &str = "automation.capabilities";
pub const TEMPLATES: &str = "automation.templates";
/// The Linear or Jira issue a pasted link or key names, as a file to attach.
pub const ISSUE: &str = "automation.issue";
pub fn handles(method: &str) -> bool {
    matches!(
        method,
        LIST | GET
            | SAVE
            | DELETE
            | RUN
            | RUNS
            | CANCEL
            | DISPATCH
            | CAPABILITIES
            | TEMPLATES
            | ISSUE
    )
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "_tag", rename_all = "snake_case", deny_unknown_fields)]
pub enum AutomationTrigger {
    #[serde(rename_all = "camelCase")]
    Schedule {
        cron: String,
        timezone: String,
        #[serde(default)]
        once_at: Option<String>,
    },
    Manual {},
    Webhook {},
    SecurityScan {},
    SnapshotBuild {},
    Github {
        events: Vec<String>,
        repositories: Vec<String>,
        actions: Vec<String>,
    },
    #[serde(rename_all = "camelCase")]
    Slack {
        events: Vec<String>,
        channel_ids: Vec<String>,
        keywords: Vec<String>,
        include_bot_messages: bool,
        #[serde(default)]
        bot_ids: Vec<String>,
        #[serde(default)]
        alerts_only: bool,
    },
    Linear(IssueTrigger),
    Jira(IssueTrigger),
}
impl AutomationTrigger {
    /// The tracker and rules of an issue trigger.
    pub fn issue(&self) -> Option<(IssueTracker, &IssueTrigger)> {
        match self {
            Self::Linear(rules) => Some((IssueTracker::Linear, rules)),
            Self::Jira(rules) => Some((IssueTracker::Jira, rules)),
            _ => None,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutomationAction {
    NewSession,
    ExistingSession,
    /// Deliver one durable event to a project Intern on this host. Saved
    /// automations and older hosts and clients know it as `zapper`.
    #[serde(rename = "zapper", alias = "intern")]
    Intern,
    CodeScan,
    AutoTriage,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AutomationConfig {
    pub project_id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub enabled: bool,
    pub triggers: Vec<AutomationTrigger>,
    pub action: AutomationAction,
    #[serde(default)]
    pub session_id: Option<String>,
    /// Stable across coordinator conversation changes.
    /// `zapperId`, its pre-rename name: saved automations hold it and older
    /// hosts refuse unknown fields.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        rename = "zapperId",
        alias = "internId"
    )]
    pub intern_id: Option<String>,
    /// A new-session run starts in its own git worktree instead of the
    /// project folder. Omitted when false so older hosts still accept it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub worktree: bool,
    /// A new-session automation starts one chat on its first run and sends
    /// every later run to that chat. Omitted when false (see `worktree`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reuse_session: bool,
    pub prompt: String,
    #[serde(deserialize_with = "automation_agent")]
    pub agent: ChatConfig,
    #[serde(default)]
    pub queue: AutomationQueue,
    #[serde(default)]
    pub rate_limit: AutomationRateLimit,
    #[serde(default)]
    pub notifications: Vec<AutomationNotification>,
    #[serde(default)]
    pub cloud_machine: Option<AutomationCloudMachine>,
    /// A scheduled Intern check-in first looks for anything new (messages in
    /// its Slack channel, changed open issues) and is skipped without a model
    /// call when there is nothing. Omitted when false (see `worktree`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub only_when_new: bool,
}
/// The scope of an automation that belongs to an Intern instead of one of its
/// projects, stored as the automation's `projectId`. The `zapper:` prefix is
/// the one saved automations and older hosts use.
pub fn intern_scope(intern_id: &str) -> String {
    format!("zapper:{intern_id}")
}
/// The Intern a [`intern_scope`] names.
pub fn scoped_intern(project_id: &str) -> Option<&str> {
    project_id
        .strip_prefix("intern:")
        .or_else(|| project_id.strip_prefix("zapper:"))
}

/// What `InternAutomations` does, beside the `internId` it does it for. The
/// owner's clients and the Intern itself share it; the engine refuses to turn
/// on what an Intern wrote until the owner does.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum InternAutomationAction {
    List,
    Save {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_revision: Option<u64>,
        automation: InternAutomationDraft,
    },
    SetEnabled {
        id: String,
        expected_revision: u64,
        enabled: bool,
    },
    Delete {
        id: String,
    },
    Run {
        id: String,
        request_id: String,
    },
    Runs {
        id: String,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InternAutomationDraft {
    pub name: String,
    pub prompt: String,
    #[serde(default)]
    pub description: String,
    pub triggers: Vec<AutomationTrigger>,
    #[serde(default)]
    pub only_when_new: bool,
    /// Only the owner's clients may set this.
    #[serde(default)]
    pub enabled: bool,
}
/// One of an Intern's automations with its latest run.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InternAutomation {
    #[serde(flatten)]
    pub automation: Automation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run: Option<AutomationRun>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AutomationQueue {
    pub enabled: bool,
    pub max_concurrency: usize,
}
impl Default for AutomationQueue {
    fn default() -> Self {
        Self {
            enabled: true,
            max_concurrency: 1,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AutomationRateLimit {
    pub count: usize,
    pub window_seconds: i64,
}
impl Default for AutomationRateLimit {
    fn default() -> Self {
        Self {
            count: 60,
            window_seconds: 3600,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Automation {
    pub id: String,
    pub revision: u64,
    pub config: AutomationConfig,
    pub created_at: i64,
    pub updated_at: i64,
    pub next_run_at: Option<i64>,
    /// Written by its Intern and off until the owner turns it on.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_approval: bool,
    /// Why the engine turned it off by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused_reason: Option<String>,
    /// What keeps it from working while it stays on, such as a signed-out
    /// Jira account. Filled in when it is read, never stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    /// The tracker whose account has to be connected, or signed in to again,
    /// to clear `problem`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem_account: Option<IssueTracker>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AutomationRunStatus {
    Queued,
    Running,
    Cancelling,
    Completed,
    Failed,
    Cancelled,
    Skipped,
}
impl AutomationRunStatus {
    pub fn terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Failed | Self::Cancelled | Self::Skipped
        )
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationRun {
    pub id: String,
    pub automation_id: String,
    pub revision: u64,
    pub event_id: String,
    pub source: String,
    pub status: AutomationRunStatus,
    pub chat_id: String,
    pub created_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub error: Option<String>,
    #[serde(default)]
    pub output: Option<String>,
    #[serde(default)]
    pub cloud: Option<AutomationCloudRun>,
    /// Key of the Linear or Jira issue that started it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issue: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationDispatch {
    pub automation_id: String,
    pub event_id: String,
    pub source: String,
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub context: std::collections::BTreeMap<String, String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AutomationSave {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub expected_revision: Option<u64>,
    pub config: AutomationConfig,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AutomationNotification {
    pub channel: NotificationChannel,
    pub destination: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationChannel {
    Slack,
    Email,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AutomationCloudMachine {
    pub project_id: String,
    pub provider_id: String,
    pub base_ref: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationCloudRun {
    pub workspace_id: String,
    pub chat_id: String,
    pub provider_id: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AutomationRegistration {
    pub id: String,
    pub revision: u64,
    pub enabled: bool,
    pub triggers: Vec<AutomationTrigger>,
    #[serde(default)]
    pub notifications: Vec<AutomationNotification>,
    pub next_run_at: Option<i64>,
}
impl From<&Automation> for AutomationRegistration {
    fn from(a: &Automation) -> Self {
        Self {
            id: a.id.clone(),
            revision: a.revision,
            enabled: a.config.enabled,
            triggers: a.config.triggers.clone(),
            notifications: a.config.notifications.clone(),
            next_run_at: a.next_run_at,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AutomationSnapshot {
    pub definitions: Vec<AutomationRegistration>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationHook {
    pub automation_id: String,
    pub url: String,
    pub token: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomationDelivery {
    pub id: String,
    pub revision: u64,
    pub event: AutomationDispatch,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AutomationResult {
    pub id: String,
    pub run_id: String,
    pub status: AutomationRunStatus,
    pub text: String,
}

// Before plan mode was independent of permissions, saved automations used
// `read-only`. Preserve that intent when upgrading an existing store.
fn automation_agent<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<ChatConfig, D::Error> {
    let mut value = serde_json::Value::deserialize(deserializer)?;
    // ChatConfig ignores unknown keys; an automation must reject policies it
    // cannot store (for example network access) instead of dropping them.
    const FIELDS: &[&str] = &[
        "harness",
        "model",
        "reasoning",
        "modelOptions",
        "sandbox",
        "plan",
    ];
    if let Some(unknown) = value
        .as_object()
        .and_then(|agent| agent.keys().find(|k| !FIELDS.contains(&k.as_str())))
    {
        return Err(serde::de::Error::custom(format!(
            "unknown agent field `{unknown}`"
        )));
    }
    if value["sandbox"] == "read-only" {
        value["sandbox"] = serde_json::json!("workspace-write");
        value["plan"] = serde_json::json!(true);
    }
    serde_json::from_value(value).map_err(serde::de::Error::custom)
}
