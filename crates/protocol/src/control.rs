//! Version negotiation for the public application control surface.
use serde::{Deserialize, Serialize};
use ts_rs::TS;

pub const API_VERSION: u32 = 1;
pub const API_INFO: &str = "ControlInfo";
pub const CALL: &str = "ControlCall";
pub const ZAPPER_COMMAND: &str = "ZapperCommand";
pub const ZAPPER_WEBSITE: &str = "ZapperWebsite";
pub const WATCH_ZAPPERS: &str = "WatchZappers";
pub const ZAPPER_FILES: &str = "ZapperFiles";
pub const ZAPPER_EVENTS: &str = "ZapperEvents";
/// One issue in full, including activity the coordinator prompt leaves out.
pub const ZAPPER_ISSUE: &str = "ZapperIssue";
pub const ACK_ZAPPER_EVENTS: &str = "AckZapperEvents";
/// What a Zapper's coordinator reads of one of its threads running on its
/// own cloud computer: `{zapperId, chatId}`, a chat id or a unique prefix.
/// Null when the chat is no such thread.
pub const ZAPPER_THREAD: &str = "ZapperThread";
/// A Zapper's own automations (see `automation::ZapperAutomationAction`).
pub const ZAPPER_AUTOMATIONS: &str = "ZapperAutomations";
/// The Slack channels a Zapper is linked to (see `slack::ZapperSlackAction`).
pub const ZAPPER_SLACK: &str = "ZapperSlack";
/// The Discord channels a Zapper can read and post in (see `discord::ZapperDiscordAction`).
pub const ZAPPER_DISCORD: &str = "ZapperDiscord";
/// Engine-to-engine: place a worker on the device that hosts it.
pub const BIND_ZAPPER_WORKER: &str = "BindZapperWorker";

/// Explicit public surface. Credential-management and raw provider transport stay private.
pub const METHODS: &[&str] = &[
    API_INFO,
    ZAPPER_COMMAND,
    WATCH_ZAPPERS,
    ZAPPER_FILES,
    ZAPPER_EVENTS,
    ZAPPER_ISSUE,
    ACK_ZAPPER_EVENTS,
    ZAPPER_THREAD,
    ZAPPER_AUTOMATIONS,
    ZAPPER_SLACK,
    ZAPPER_DISCORD,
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
