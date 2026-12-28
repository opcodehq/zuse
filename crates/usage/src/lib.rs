//! Read-only usage imports and report projections shared by the host's dashboard RPCs.
pub mod aggregate;
pub mod import;
pub mod ledger;
pub mod pricing;
pub mod turns;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
pub use zuse_protocol::{usage::*, usage_prices::*};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub id: String,
    pub source_id: String,
    pub source_label: String,
    pub provider_id: String,
    pub model: String,
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_session_id: Option<String>,
    pub project_path: Option<String>,
    pub workspace_path: Option<String>,
    pub started_at: DateTime<Utc>,
    pub ended_at: DateTime<Utc>,
    #[serde(flatten)]
    pub tokens: TokenCounts,
    pub cost_usd: Option<f64>,
    #[serde(default)]
    pub fast: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_tier_known: Option<bool>,
    pub provenance: String,
    pub confidence: String,
    pub possible_duplicate: bool,
}
impl Record {
    /// IDs depend on source identity, never file order or the scan's wall clock.
    pub fn identify(&mut self, identity: &str) {
        self.id = format!(
            "{}-{:x}",
            self.source_id,
            Sha256::digest(identity.as_bytes())
        );
        self.cost_usd = self.cost_usd.filter(|cost| cost.is_finite() && *cost >= 0.);
    }
}
#[derive(Debug, Clone, Eq, Ord, PartialEq, PartialOrd)]
pub struct SessionLink {
    pub chat_id: String,
    pub source_id: String,
    pub session_id: String,
}

#[derive(Debug, Clone)]
pub struct FundingWindow {
    pub chat_id: String,
    pub session_id: String,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub funding: FundingSource,
}

#[derive(Debug, Clone)]
pub struct ServiceTierWindow {
    pub chat_id: String,
    pub session_id: String,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub fast: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Data {
    pub records: Vec<Record>,
    pub sources: Vec<SourceStatus>,
    pub session_links: Vec<SessionLink>,
    pub funding_windows: Vec<FundingWindow>,
    pub service_tier_windows: Vec<ServiceTierWindow>,
    /// From chats in Zuse only; other sources have no turns.
    pub turns: Vec<turns::Turn>,
    pub pull_requests: Vec<turns::OpenedPullRequest>,
    /// The prices the user set, as the estimates in `records` used them.
    pub custom_prices: CustomPrices,
}

impl Data {
    /// Apply Zuse-recorded per-turn Codex service tiers to Codex rollout records
    /// whose rollout JSONL omitted `service_tier`.
    pub fn apply_service_tier_windows(&mut self) {
        if self.service_tier_windows.is_empty() {
            return;
        }
        let mut by_session: std::collections::HashMap<&str, Vec<&ServiceTierWindow>> =
            std::collections::HashMap::new();
        for window in &self.service_tier_windows {
            by_session
                .entry(window.session_id.as_str())
                .or_default()
                .push(window);
        }
        for windows in by_session.values_mut() {
            windows.sort_by_key(|w| w.start);
        }
        for record in &mut self.records {
            if record.source_id != "codex" || record.service_tier_known == Some(true) {
                continue;
            }
            let Some(session) = record
                .harness_session_id
                .as_deref()
                .or(record.session_id.as_deref())
            else {
                continue;
            };
            let Some(windows) = by_session.get(session) else {
                continue;
            };
            let end = windows.partition_point(|w| w.start <= record.started_at);
            if let Some(idx) = end.checked_sub(1)
                && let Some(window) = windows.get(idx)
                && record.ended_at <= window.end
            {
                record.fast = window.fast;
                record.service_tier_known = Some(true);
                record.confidence = "exact".into();
            }
        }
    }
}
