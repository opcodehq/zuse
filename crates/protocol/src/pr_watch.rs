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
    /// The PR's state as last observed: `OPEN`, `CLOSED` or `MERGED`. Absent
    /// from older engines and before the first observation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_state: Option<String>,
    /// A draft PR holds auto-fix until it is marked ready for review.
    #[serde(default)]
    pub draft: bool,
}

impl PrWatchStatus {
    /// Whether the PR is known to have merged or closed.
    pub fn finished(&self) -> bool {
        self.pr_state
            .as_deref()
            .is_some_and(|state| state != "OPEN")
    }

    /// Whether a person may turn auto-fix on now. A draft may: auto-fix waits
    /// for it to be marked ready. Older engines only report `can_auto_fix`.
    pub fn can_enable_auto_fix(&self) -> bool {
        match self.pr_state.as_deref() {
            Some(state) => state == "OPEN",
            None => self.can_auto_fix,
        }
    }

    /// Whether every follow-up in the budget has been sent.
    pub fn exhausted(&self) -> bool {
        self.attempts >= self.max_attempts.max(1)
    }
}

/// Which of a chat's pull requests get auto-fix without being asked. A
/// person's choice on an existing watch always wins.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PrAutoFixScope {
    /// Never on unless turned on for a PR.
    Off,
    /// PRs a chat opens itself.
    #[default]
    Opened,
    /// Every PR on a chat's branch: opened, pushed to or linked.
    All,
}

impl PrAutoFixScope {
    pub const ALL: [Self; 3] = [Self::Off, Self::Opened, Self::All];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Opened => "PRs a chat opens",
            Self::All => "All of a chat's PRs",
        }
    }
}

/// Host-wide defaults for new watches (`GetPrWatchDefaults`/`SetPrWatchDefaults`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PrWatchDefaults {
    pub auto_fix: PrAutoFixScope,
    /// Bots whose reviews and comments Auto-fix acts on; empty means none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub review_bots: Vec<String>,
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
