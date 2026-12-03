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
