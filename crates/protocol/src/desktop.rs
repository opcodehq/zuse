//! Per-chat desktop activity and the exact observed target. Images are fetched separately.
use serde::{Deserialize, Serialize};

/// OS permission setup and a chat's explicit choice are independent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AccessMode {
    #[default]
    Off,
    Once,
    Chat,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Permission {
    pub name: String,
    pub granted: bool,
    pub description: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupStatus {
    pub platform: String,
    pub executable: Option<String>,
    pub configured: bool,
    pub enabled: bool,
    pub ready: bool,
    pub permissions: Vec<Permission>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Access {
    pub mode: AccessMode,
    pub active: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    pub revision: u64,
    pub phase: String,
    pub tool: Option<String>,
    pub app: Option<String>,
    pub window_id: Option<u64>,
    pub title: Option<String>,
    pub updated_at: Option<String>,
    pub captured_at: Option<String>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    #[serde(default)]
    pub streaming: bool,
    pub state: State,
    pub frame: Option<crate::simulators::Frame>,
    pub live: bool,
}
