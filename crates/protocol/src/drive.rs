//! The scope Drive's HTTP contract. A file version is stored as sealed parts
//! in the same format as direct attachment uploads ([`crate::cloud_assets`]),
//! so one uploader and one reader serve both.
use serde::{Deserialize, Serialize};

/// Largest file one version holds.
pub const MAX_BYTES: usize = 100 * 1024 * 1024;
/// Longest item name, in bytes.
pub const MAX_NAME_BYTES: usize = 255;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Folder,
    File,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    View,
    Edit,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub id: String,
    pub parent_id: Option<String>,
    pub name: String,
    pub kind: Kind,
    /// The current version of a file; `None` for a folder.
    pub version: Option<u64>,
    pub size_bytes: Option<u64>,
    /// What the caller may do with it.
    pub access: Access,
    pub updated_at: i64,
}

/// `POST /v1/drive/folders`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewFolder {
    pub parent_id: Option<String>,
    pub name: String,
}

/// `POST /v1/drive/uploads`: a new file (`item_id` absent) or a new version of
/// one. Repeating it with the same `upload_id` returns the same object and key.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartUpload {
    pub upload_id: String,
    pub parent_id: Option<String>,
    pub item_id: Option<String>,
    pub name: String,
    pub size_bytes: usize,
    /// For a new version: the version it replaces.
    pub expected_version: Option<u64>,
}

/// Where to PUT the sealed parts. Seal part `seq` with
/// `cloud_assets::cipher::seal(key, object_id, seq, size_bytes, plain)`.
/// Never Debug: it carries the file key.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Upload {
    pub upload_id: String,
    pub object_id: String,
    pub key: String,
    pub parts: Vec<crate::cloud_assets::PartLink>,
    pub expires_at: i64,
}

/// `POST /v1/drive/uploads/commit`, once every part is stored.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Commit {
    pub upload_id: String,
    /// Unpadded base64url SHA-256 of the plaintext file.
    pub sha256: String,
}

/// `POST /v1/drive/items/{id}`: rename, move, or both. Moving to the top
/// level is `parent_id: null` with `move_to_top: true`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    pub name: Option<String>,
    pub parent_id: Option<String>,
    #[serde(default)]
    pub move_to_top: bool,
}

/// A file version's sealed parts. Never Debug: it carries the file key.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Content {
    pub object_id: String,
    pub version: u64,
    pub size_bytes: u64,
    pub sha256: String,
    pub links: crate::cloud_assets::Links,
}
