use super::*;

/// One user image build as the owner sees it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MachineImageBuild {
    /// `queued`, `building`, `ready` or `failed`.
    pub state: String,
    /// While building: `allocate`, `setup`, `sanitize`, `capture`, `verify`…
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
    /// Why it was built: `recipe`, `base`, `manual`, `refresh`, `use`.
    #[serde(default)]
    pub reason: String,
    /// The machine recipe revision it was built from.
    #[serde(default)]
    pub recipe_revision: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_release_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub built_at: Option<i64>,
    /// When the worker started building it (absent while queued).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Redacted tail of the setup script's output, for a failed build.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_excerpt: Option<String>,
    #[serde(default)]
    pub updated_at: i64,
    /// Repositories this image holds (`baked`, at `commit`) or left out
    /// (`skipped`, with `reason`). Computers on it fetch only newer commits
    /// of a baked repository and clone the others.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repositories: Vec<MachineImageRepository>,
}

/// One repository in a machine image's build.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MachineImageRepository {
    pub repository_identity: String,
    /// `baked` or `skipped`.
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}
