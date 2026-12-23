//! Version negotiation for the public application control surface.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

pub const API_VERSION: u32 = 1;
pub const API_INFO: &str = "ControlInfo";
pub const CALL: &str = "ControlCall";
pub const INTERN_COMMAND: &str = "InternCommand";
pub const INTERN_WEBSITE: &str = "InternWebsite";
pub const WATCH_INTERNS: &str = "WatchInterns";
pub const INTERN_FILES: &str = "InternFiles";
pub const INTERN_EVENTS: &str = "InternEvents";
/// One issue in full, including activity the coordinator prompt leaves out.
pub const INTERN_ISSUE: &str = "InternIssue";
/// Concise handoff digest of what an Intern recently shipped and added to shared team memory.
pub const INTERN_DIGEST: &str = "InternDigest";
pub const ACK_INTERN_EVENTS: &str = "AckInternEvents";
/// What an Intern's coordinator reads of one of its threads running on its
/// own cloud computer: `{internId, chatId}`, a chat id or a unique prefix.
/// Null when the chat is no such thread.
pub const INTERN_THREAD: &str = "InternThread";
/// An Intern's own automations (see `automation::InternAutomationAction`).
pub const INTERN_AUTOMATIONS: &str = "InternAutomations";
/// The Slack channels an Intern is linked to (see `slack::InternSlackAction`).
pub const INTERN_SLACK: &str = "InternSlack";
/// The Discord channels an Intern can read and post in (see `discord::InternDiscordAction`).
pub const INTERN_DISCORD: &str = "InternDiscord";
/// Workspace-wide shared team memory readable and writable by Interns (and later chats).
pub const TEAM_MEMORY: &str = "TeamMemory";
/// Engine-to-engine: place a worker on the device that hosts it.
pub const BIND_INTERN_WORKER: &str = "BindInternWorker";

/// Explicit public surface. Credential-management and raw provider transport stay private.
pub const METHODS: &[&str] = &[
    API_INFO,
    INTERN_COMMAND,
    WATCH_INTERNS,
    INTERN_FILES,
    INTERN_EVENTS,
    INTERN_ISSUE,
    INTERN_DIGEST,
    ACK_INTERN_EVENTS,
    INTERN_THREAD,
    INTERN_AUTOMATIONS,
    INTERN_SLACK,
    INTERN_DISCORD,
    TEAM_MEMORY,
    "ControlUpdateStatus",
    "RetryControlUpdate",
    "EngineInfo",
    "ManageMcpConnections",
    "WatchDevices",
    "WatchSpaces",
    "WatchChats",
    "WatchSessions",
    // Pins, sections, attention policies and the worker sidebar mode.
    "WatchSidebarPreferences",
    "Mutate",
    "ListHarnesses",
    "ListModels",
    "ListSkills",
    "ListCommands",
    "QueueCommand",
    "WatchDocMessages",
    "WatchQueue",
    "QueueMessage",
    "UpdateQueuedMessage",
    "RemoveQueuedMessage",
    "SendQueuedMessageNow",
    "SteerQueuedMessageNow",
    "ListRepos",
    "AddRepo",
    "CloneRepo",
    "CreateRepo",
    "ListBranches",
    "ListRefs",
    "ListGitHistory",
    "SearchGitHistory",
    "FetchAll",
    "SwitchRef",
    "CreateWorktree",
    "DeleteWorktree",
    "GetWorktreeSettings",
    "SetWorktreeSettings",
    "ListWorkspaceDirectory",
    "SearchWorkspaceFiles",
    "SearchWorkspaceContent",
    "ReadWorkspaceFile",
    "ReadWorkspaceFileChunk",
    "WriteWorkspaceFile",
    "MoveWorkspaceEntry",
    "DeleteWorkspaceEntry",
    "WatchWorkspaceFiles",
    "OpenTerminal",
    "SubscribeTerminal",
    "WriteTerminal",
    "ResizeTerminal",
    "CloseTerminal",
    "WatchCheckoutDiffs",
    "WatchWorkspaceGitStatus",
    "GetCheckoutDiff",
    "GetCheckoutFileDiffText",
    "WatchCheckoutChangeRequest",
    "ListChangeRequestPage",
    "GetChangeRequest",
    "GetChangeRequestDiff",
    "PostChangeRequestComment",
    "ListProjectActions",
    "UpsertProjectAction",
    "DeleteProjectAction",
    "RunProjectAction",
    "SetProjectEnvironment",
    "GetWorktreeEnvironment",
    "GetUsageResume",
    "SetUsageResume",
    "ResumeUsageLimit",
    "GetTitleSettings",
    "SetTitleSettings",
    "InspectRecovery",
    "ResolveRecovery",
    "UpdateStatus",
    "ApplyUpdate",
];

#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ControlInfo {
    pub api_version: u32,
    pub app_version: String,
    pub capabilities: Vec<String>,
    pub methods: Vec<String>,
    #[ts(type = "Record<string, unknown>")]
    pub schemas: serde_json::Value,
}
