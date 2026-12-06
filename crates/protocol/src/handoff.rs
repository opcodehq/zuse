//! Checkpoint transport only. Staging does not admit or run a cloud task.
use serde::{Deserialize, Serialize};

pub const EXPORT: &str = "ExportTaskCheckpoint";
pub const STAGE: &str = "StageTaskCheckpoint";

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
