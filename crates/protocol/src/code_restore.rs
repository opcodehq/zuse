//! Restoring a chat's files to how they were after one of its replies.
use serde::{Deserialize, Serialize};

/// `GetCodeRestore` and `PreviewCodeRestore`. `message_id` is a reply, or the
/// row an earlier restore left, which undoes that restore.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeRestoreTarget {
    pub chat_id: String,
    pub message_id: String,
}

/// Whether a restore can be offered right now.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeRestoreStatus {
    /// Why not, in words for the person. Absent when it can.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RestoreChange {
    /// Changed since: gets its earlier content.
    Restored,
    /// Created since: deleted.
    Removed,
    /// Deleted since: created again.
    BroughtBack,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreFile {
    pub path: String,
    pub change: RestoreChange,
    /// Also changed outside this chat's turns: by hand, or by another chat.
    #[serde(default)]
    pub outside: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeRestorePreview {
    pub files: Vec<RestoreFile>,
    /// Paths that differ but stay: submodules, files that were ignored then,
    /// and untracked content too large to save.
    #[serde(default)]
    pub left_alone: Vec<String>,
    /// The state this list was made for; `RestoreCode` refuses any other.
    pub expected: String,
    /// Ask first. False only when undoing a restore nothing changed since.
    pub confirm: bool,
    /// Commits differ from then; they stay, and restored files show as
    /// uncommitted changes.
    #[serde(default)]
    pub commits_kept: bool,
    /// The branch checked out then, when it is another one now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch_then: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreCodeRequest {
    pub chat_id: String,
    pub message_id: String,
    pub expected: String,
}

/// The restore as its transcript row shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoredCode {
    /// Transcript entry of the restore; restoring to it undoes it.
    pub marker_id: String,
    pub message_id: String,
    /// When the restored-to reply was written, in epoch milliseconds.
    pub message_at: i64,
    /// This was the undo of a restore.
    pub undone: bool,
}
