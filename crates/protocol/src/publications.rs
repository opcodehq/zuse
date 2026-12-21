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
    /// on reads made for a person. The computer that created a publication
    /// switches it with its own credential instead.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_change_visibility: bool,
    /// Who last switched it between private and public; absent until someone does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visibility_changed_by: Option<VisibilityActor>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ActorKind {
    /// A person through account sharing controls; `id` is their account.
    Person,
    /// The agent on the computer that created the publication, through that
    /// computer's credential; `id` is the computer, `name` the Intern when
    /// the change came from one.
    Computer,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct VisibilityActor {
    pub kind: ActorKind,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub at: i64,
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

/// A computer switching one of its own publications between private and
/// public. It never changes who else may read a private one.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuntimeVisibilityRequest {
    pub request_id: String,
    pub expected_revision: i64,
    pub visibility: Visibility,
    /// The Intern that asked, as the computer names it. Shown, never trusted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor_name: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActivateRequest {
    pub version_id: String,
    pub request_id: String,
    pub expected_revision: i64,
}
