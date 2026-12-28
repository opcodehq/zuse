//! Whether a computer stays awake while agents work on it. Cloud computers
//! are not covered: the cloud decides when those sleep.
use serde::{Deserialize, Serialize};

/// When agents at work keep the computer awake.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KeepAwakeWhen {
    Never,
    /// Not on battery, so work somebody forgot about cannot drain a laptop.
    /// A computer without a battery is always plugged in.
    #[default]
    PluggedIn,
    Always,
}

impl KeepAwakeWhen {
    pub const ALL: [Self; 3] = [Self::PluggedIn, Self::Always, Self::Never];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum KeepAwakeUnavailable {
    /// Linux grants it only inside a login session, and Zuse runs without one.
    NoLoginSession,
    /// The system does not offer it. Also what a newer engine calls something
    /// else.
    #[serde(other)]
    Unsupported,
}

/// `WatchKeepAwake` item and `SetKeepAwake` reply.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct KeepAwakeStatus {
    pub when: KeepAwakeWhen,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<KeepAwakeUnavailable>,
    /// The chats whose work keeps the computer awake now.
    pub chats: Vec<String>,
    /// Work in another workspace open on the computer keeps it awake too.
    pub elsewhere: bool,
    /// Agents work, but the computer may sleep: it runs on battery.
    pub on_battery: bool,
}

impl KeepAwakeStatus {
    pub fn awake(&self) -> bool {
        self.elsewhere || !self.chats.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetKeepAwakeRequest {
    pub when: KeepAwakeWhen,
}
