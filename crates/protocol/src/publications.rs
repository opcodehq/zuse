//! Immutable, versioned static publications.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FileSpec {
    pub path: String,
    pub sha256: String,
    pub size: u64,
    pub content_type: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BeginRequest {
    pub publication_id: String,
    pub request_id: String,
    pub name: String,
    pub files: Vec<FileSpec>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommitRequest {
    pub publication_id: String,
    pub version_id: String,
    pub request_id: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Visibility {
    Private,
    Public,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Publication {
    pub id: String,
    pub name: String,
    pub url: String,
    pub visibility: Visibility,
    pub state: String,
    pub revision: i64,
    pub version_id: Option<String>,
    pub source_workspace_id: String,
    #[serde(default)]
    pub recipients: Vec<String>,
    /// The reader may switch it between private and public: the owner of a
    /// personal publication, or an admin of the team that owns it. Set only
    /// on reads made for a person; agents never get a way to switch it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_change_visibility: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Upload {
    pub path: String,
    pub url: String,
    pub headers: BTreeMap<String, String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BeginResponse {
    pub publication: Publication,
    pub version_id: String,
    pub uploads: Vec<Upload>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MutationRequest {
    pub request_id: String,
    pub expected_revision: i64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VisibilityRequest {
    pub request_id: String,
    pub expected_revision: i64,
    pub visibility: Visibility,
    #[serde(default)]
    pub recipients: Option<Vec<String>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActivateRequest {
    pub version_id: String,
    pub request_id: String,
    pub expected_revision: i64,
}
