//! Cloud phones run by Zuse cloud: hosted iOS simulators and Android emulators that agents
//! drive through the device tools. Phones bill Zuse credits per minute while running, or
//! the workspace's own Revyl account when an admin connected one.
use serde::{Deserialize, Serialize};

/// Zuse credit per minute a phone runs ($5.40 an hour), for iOS and Android alike.
pub const RATE_MICROS_PER_MINUTE: i64 = 90_000;
/// A phone stops after this long, however busy.
pub const MAX_SESSION_MS: i64 = 60 * 60_000;

/// Credit for a phone that ran for `ms`: whole minutes, rounded up, at least one.
pub fn phone_time_micros(ms: i64) -> i64 {
    let minutes = (ms.max(0) + 59_999) / 60_000;
    minutes.max(1).saturating_mul(RATE_MICROS_PER_MINUTE)
}

/// How a workspace's phones bill.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PhoneBilling {
    Credits,
    OwnKey,
}

/// What Settings shows. `available` is false with a `reason` code when phones cannot start.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhoneSettings {
    pub enabled: bool,
    pub can_manage: bool,
    pub available: bool,
    pub reason: Option<String>,
    pub billing: PhoneBilling,
    /// Last characters of the connected Revyl key, never the key.
    pub own_key_hint: Option<String>,
    pub rate_micros_per_minute: i64,
    pub max_phones: u32,
    pub running: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdatePhoneSettings {
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectRevylKey {
    pub api_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartPhone {
    pub chat_id: String,
    pub platform: String,
    pub model: String,
    pub os_version: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PhoneState {
    Starting,
    Running,
    Stopping,
    Stopped,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudPhone {
    pub phone_id: String,
    pub chat_id: String,
    pub platform: String,
    pub model: String,
    pub os_version: String,
    pub state: PhoneState,
    pub billing: PhoneBilling,
    pub screen_width: Option<u32>,
    pub screen_height: Option<u32>,
    pub error: Option<String>,
    pub created_at: i64,
    pub ready_at: Option<i64>,
    pub ended_at: Option<i64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn phone_time_rounds_up_to_whole_minutes() {
        assert_eq!(phone_time_micros(0), 90_000);
        assert_eq!(phone_time_micros(60_000), 90_000);
        assert_eq!(phone_time_micros(60_001), 180_000);
        assert_eq!(phone_time_micros(MAX_SESSION_MS), 5_400_000);
    }
}
