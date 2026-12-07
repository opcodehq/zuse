//! Host-owned pull request watches. Follow-up permission is separate from
//! observation: a watch reads CI, review feedback and mergeability, and only an
//! enabled auto-fix sends the conversation back to address them.
use crate::change_request_assessment::CiState;
use serde::{Deserialize, Serialize};

/// Automatic follow-ups a watch may send before a person restarts the budget.
pub const MAX_REPAIR_ATTEMPTS: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrWatchRequest {
    pub chat_id: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetPrWatchRequest {
    #[serde(flatten)]
    pub watch: PrWatchRequest,
    pub enabled: bool,
    pub auto_fix: bool,
    /// Deliberate fresh budget after reviewing the previous repairs.
    #[serde(default)]
    pub reset_attempts: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrWatchStatus {
    pub chat_id: String,
    pub url: String,
    pub branch: String,
    pub enabled: bool,
    pub auto_fix: bool,
    pub attempts: usize,
    pub max_attempts: usize,
    pub ci: CiState,
    /// Monotonic per watch; banners consume transitions even when muted.
    pub failure_sequence: u64,
    pub error: Option<String>,
    pub repairing: bool,
    pub can_auto_fix: bool,
    /// What the latest automatic follow-up addressed, e.g. "failing CI and 2
    /// review comments". Absent from older engines and before the first one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_follow_up: Option<String>,
}

/// Initial snapshots seed silently; later failures are consumed regardless of
/// output preferences, so muted notifications never replay when unmuted.
#[derive(Default)]
pub struct PrWatchNotificationState {
    seen: std::collections::HashMap<String, u64>,
    seeded: bool,
}

impl PrWatchNotificationState {
    pub fn consume(&mut self, statuses: Vec<PrWatchStatus>) -> Vec<PrWatchStatus> {
        let seeded = self.seeded;
        self.seeded = true;
        statuses
            .into_iter()
            .filter(|status| {
                let key = format!("{}\n{}", status.chat_id, status.url);
                let previous = self.seen.insert(key, status.failure_sequence).unwrap_or(0);
                seeded && status.failure_sequence > previous
            })
            .collect()
    }
}
