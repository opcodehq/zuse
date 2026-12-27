//! What Zuse keeps on one computer's disk, for Settings → Storage.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct StorageSettings {
    /// Clear an archive's large files this many days after its chat was
    /// archived. `None`: never. The chat, its code and small files stay.
    pub clear_archives_after_days: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LeftoverKind {
    App,
    Installer,
    TestResults,
    Framework,
    Compressed,
    /// A copy of a repository. It may hold commits nothing else has.
    Repository,
    Database,
    /// Also what a newer engine calls something else.
    #[serde(other)]
    File,
}

impl LeftoverKind {
    /// It may hold work that exists nowhere else, so only a person who chose
    /// it removes it: never an age limit or "Remove all".
    pub fn may_hold_work(self) -> bool {
        matches!(self, Self::Repository | Self::Database)
    }
}

/// One large file or bundle an archive keeps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredItem {
    /// Relative to the archived checkout.
    pub path: String,
    pub bytes: u64,
    pub kind: LeftoverKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredArchive {
    pub id: String,
    /// Missing when the archive could not be matched to a chat.
    pub chat_id: Option<String>,
    pub title: Option<String>,
    pub folder: String,
    pub project: String,
    pub archived_at: Option<DateTime<Utc>>,
    /// Everything kept, small files included.
    pub bytes: u64,
    pub items: Vec<StoredItem>,
}

/// `GetStorageUsage`, `SetStorageSettings` and `ClearArchiveFiles` reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageUsage {
    pub settings: StorageSettings,
    pub disk_free_bytes: Option<u64>,
    pub worktrees_bytes: u64,
    pub archives_bytes: u64,
    pub turns_bytes: u64,
    pub chats_bytes: u64,
    /// Largest first.
    pub archives: Vec<StoredArchive>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClearArchiveFilesRequest {
    pub archives: Vec<ArchiveFiles>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveFiles {
    /// [`StoredArchive::id`].
    pub id: String,
    /// [`StoredItem::path`]s.
    pub paths: Vec<String>,
}
