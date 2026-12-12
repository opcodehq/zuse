//! Checkpoint transport only. Staging does not admit or run a cloud task.
use serde::{Deserialize, Serialize};

pub const EXPORT: &str = "ExportTaskCheckpoint";
pub const STAGE: &str = "StageTaskCheckpoint";
/// A new workspace chat carrying an exported local checkpoint.
pub const WORKSPACE_PURPOSE: &str = "private-workspace-handoff";
/// A private workspace destination that will import a checkpoint through object storage.
pub const WORKSPACE_MOVE_PURPOSE: &str = "private-workspace-move";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExportRequest {
    pub chat_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Exported {
    /// Read with ReadAttachmentChunk, then send with UploadChunk/UploadCommit.
    pub path: String,
    pub sha256: String,
    pub size_bytes: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StageRequest {
    pub request_id: String,
    /// Committed upload on the receiving engine, not a sender filesystem path.
    pub upload_path: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Staged {
    pub request_id: String,
    pub checkpoint_sha256: String,
    pub destination_device_id: String,
}

/// Cloud computer: capture a chat (checkpoint format 2) and upload it for
/// handoff `handoff_id` through signed links, in the background. It waits
/// for a running turn that is being interrupted to stop first. Progress and
/// failures are reported on the handoff record, so the reply comes at once
/// and a dropped connection does not stop the export. Repeating it while
/// that handoff's export runs is a no-op.
pub const EXPORT_CLOUD: &str = "ExportHandoffCheckpoint";
/// Destination engine: move a cloud chat here (device-addressable). Never
/// served by a cloud computer.
pub const MOVE_CLOUD_CHAT: &str = "MoveCloudChat";
/// This computer's engine: the latest handoff of a cloud chat (or null), so
/// a cloud chat can show "Moved to <device>".
pub const CLOUD_HANDOFF_STATUS: &str = "CloudHandoffStatus";

/// Cloud computer: claim handoff `handoff_id` (a device's chat moving here),
/// download its checkpoint straight from storage, restore it into the
/// checkout of conversation `chat_id` and import its history. Runs in the
/// background and reports on the handoff record, like [`EXPORT_CLOUD`].
pub const IMPORT_CLOUD: &str = "ImportHandoffCheckpoint";
/// This computer's engine: move one of its chats to a new cloud computer.
/// Streams [`MoveProgress`] until `done` or `failed`.
pub const MOVE_CHAT_TO_CLOUD: &str = "MoveChatToCloud";
/// This computer's engine: where a chat of this computer moved
/// ([`LocalMove`] or null).
pub const LOCAL_CHAT_MOVE: &str = "LocalChatMove";
/// This computer's engine: every chat of this computer that moved or is
/// moving, as `{ chatId: LocalMove }`, so the app lists each moved chat
/// once (where it is now).
pub const LOCAL_CHAT_MOVES: &str = "LocalChatMoves";

/// `ImportHandoffCheckpoint` parameters.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CloudImportRequest {
    pub handoff_id: String,
    /// The conversation on the computer the chat moves into.
    pub chat_id: String,
}

/// `MoveChatToCloud`: move chat `chat_id` of this computer to a new cloud
/// computer. `create` is the new computer's request (as `CloudCreate` takes
/// it, without a first message); the move reuses its idempotency key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveChatToCloudRequest {
    pub chat_id: String,
    pub expected_account_id: String,
    #[serde(default)]
    pub expected_organization_id: Option<String>,
    /// Repeating a request with the same id follows the same move.
    pub request_id: String,
    pub create: serde_json::Value,
}

/// `LocalChatMove` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalChatMoveRequest {
    pub chat_id: String,
}

/// A chat of this computer that moved to a cloud computer. While it is
/// set, the chat here is inactive: its agent runs nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalMove {
    pub handoff_id: String,
    pub workspace_id: String,
    /// The conversation on the computer.
    pub session_id: String,
    /// "Cloud".
    pub destination_name: String,
    pub moved_at: i64,
    pub expected_account_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_organization_id: Option<String>,
    /// Moved back: the chat on this computer that continues it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub returned_chat_id: Option<String>,
    /// The move is still underway (the chat here is already held).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub moving: bool,
}

/// `CloudHandoffStatus` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudHandoffStatusRequest {
    pub workspace_id: String,
    pub session_id: String,
    pub expected_account_id: String,
    #[serde(default)]
    pub expected_organization_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CloudExportRequest {
    pub handoff_id: String,
    /// The chat's session id on the computer.
    pub chat_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudExportAccepted {
    pub handoff_id: String,
}

/// `MoveCloudChat`: move cloud chat `session_id` of computer `workspace_id`
/// to the engine serving the request (this computer, or another device by
/// `targetDeviceId`). Streams [`MoveProgress`] until `done` or `failed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveCloudChatRequest {
    pub workspace_id: String,
    pub session_id: String,
    pub expected_account_id: String,
    #[serde(default)]
    pub expected_organization_id: Option<String>,
    /// The name the cloud chat shows: "Moved to <name>".
    pub destination_name: String,
    /// Repeating a request with the same id follows the same move.
    pub request_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MoveStage {
    /// The cloud computer is stopping the turn and capturing the chat.
    Preparing,
    /// The checkpoint is going up to storage.
    Uploading,
    /// This computer is downloading and restoring it.
    Restoring,
    /// Adopting the chat here.
    Starting,
    Done,
    Failed,
}

/// Milliseconds spent in each step of a finished move.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveTimings {
    pub prepare_ms: u64,
    pub upload_ms: u64,
    pub download_ms: u64,
    pub restore_ms: u64,
    pub total_ms: u64,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveProgress {
    pub stage: MoveStage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_id: Option<String>,
    /// The chat here, once adopted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<String>,
    /// Where the code landed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timings: Option<MoveTimings>,
    /// A move to the cloud: the new cloud computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
}

impl MoveProgress {
    pub fn at(stage: MoveStage) -> Self {
        Self {
            stage,
            handoff_id: None,
            chat_id: None,
            space_id: None,
            path: None,
            error: None,
            timings: None,
            workspace_id: None,
        }
    }
}
