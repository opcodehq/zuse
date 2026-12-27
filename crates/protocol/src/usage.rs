//! Recorded usage is separate from context occupancy and live plan allowances.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

pub const OVERVIEW: &str = "UsageOverview";
pub const SESSIONS: &str = "UsageSessions";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenCounts {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_creation_tokens: u64,
    pub reasoning_tokens: u64,
}
impl TokenCounts {
    pub fn total(&self) -> u64 {
        self.input_tokens
            .saturating_add(self.output_tokens)
            .saturating_add(self.cache_read_tokens)
            .saturating_add(self.cache_creation_tokens)
            .saturating_add(self.reasoning_tokens)
    }
    pub fn add(&mut self, other: &Self) {
        self.input_tokens = self.input_tokens.saturating_add(other.input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(other.output_tokens);
        self.cache_read_tokens = self
            .cache_read_tokens
            .saturating_add(other.cache_read_tokens);
        self.cache_creation_tokens = self
            .cache_creation_tokens
            .saturating_add(other.cache_creation_tokens);
        self.reasoning_tokens = self.reasoning_tokens.saturating_add(other.reasoning_tokens);
    }
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CostStatus {
    Known,
    Partial,
    #[default]
    Unknown,
}
impl CostStatus {
    /// Of `count` records, `priced` have a known cost.
    pub fn of(priced: usize, count: usize) -> Self {
        match priced {
            0 => Self::Unknown,
            priced if priced == count => Self::Known,
            _ => Self::Partial,
        }
    }
}
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    #[serde(flatten)]
    pub tokens: TokenCounts,
    pub cost_usd: Option<f64>,
    pub cost_status: CostStatus,
    pub record_count: usize,
    pub possible_duplicate_count: usize,
}
impl Summary {
    /// Merge totals for disjoint sets of records.
    pub fn add(&mut self, other: &Self) {
        self.tokens.add(&other.tokens);
        self.possible_duplicate_count += other.possible_duplicate_count;
        if other.record_count == 0 {
            return;
        }
        self.cost_status = if self.record_count == 0 || self.cost_status == other.cost_status {
            other.cost_status
        } else {
            CostStatus::Partial
        };
        self.record_count += other.record_count;
        if let Some(cost) = other.cost_usd {
            *self.cost_usd.get_or_insert(0.) += cost;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    pub key: String,
    pub label: String,
    pub started_at: Option<DateTime<Utc>>,
    pub ended_at: Option<DateTime<Utc>>,
    pub source_ids: Vec<String>,
    #[serde(flatten)]
    pub summary: Summary,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceStatus {
    pub id: String,
    pub label: String,
    pub detected: bool,
    pub record_count: usize,
    pub paths: Vec<String>,
    pub warning: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    pub bucket: String,
    pub generated_at: DateTime<Utc>,
    pub summary: Summary,
    pub session_count: usize,
    pub previous_summary: Option<Summary>,
    pub previous_session_count: Option<usize>,
    pub groups: Vec<Group>,
    pub by_source: Vec<Group>,
    pub by_model: Vec<Group>,
    pub by_project: Vec<Group>,
    pub previous_by_source: Vec<Group>,
    pub previous_by_model: Vec<Group>,
    pub previous_by_project: Vec<Group>,
    pub sources: Vec<SourceStatus>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionsPage {
    pub rows: Vec<Group>,
    pub total: usize,
    pub next_offset: Option<usize>,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Request {
    pub since: Option<DateTime<Utc>>,
    pub until: Option<DateTime<Utc>>,
    pub project_id: Option<String>,
    pub timezone: Option<String>,
    pub force_refresh: bool,
    pub query: String,
    pub provider_id: Option<String>,
    pub sort: SessionSort,
    pub offset: usize,
    pub limit: Option<usize>,
}
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SessionSort {
    #[default]
    Tokens,
    Cost,
    LastActive,
}

pub use crate::methods::{INTERN_USAGE_SUMMARY as INTERN_SUMMARY, USAGE_SUMMARY as SUMMARY};

#[derive(Debug, Clone, Copy, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FundingSource {
    Subscription,
    ApiKey,
}

impl FundingSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::Subscription => "Subscription",
            Self::ApiKey => "API key",
        }
    }
}

/// Usage retained in a cloud checkpoint contains only attribution and metering.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeteredRecord {
    pub id: String,
    pub model: String,
    pub started_at: DateTime<Utc>,
    pub ended_at: DateTime<Utc>,
    pub tokens: TokenCounts,
    pub cost_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub funding: Option<FundingSource>,
    #[serde(default)]
    pub partial: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointUsage {
    pub records: Vec<MeteredRecord>,
    pub partial: bool,
}

pub const CHECKPOINT_RECORD_LIMIT: usize = 512;

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SummaryRequest {
    pub machine_id: Option<String>,
    pub chat_id: Option<String>,
    /// Aggregate every conversation in this thread, including closed tabs.
    pub thread_id: Option<String>,
    pub since: Option<DateTime<Utc>>,
    pub until: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedSummary {
    pub generated_at: DateTime<Utc>,
    pub summary: Summary,
    pub partial: bool,
    pub by_day: Vec<Group>,
    pub by_model: Vec<Group>,
    #[serde(default)]
    pub by_funding: Vec<Group>,
    pub by_machine: Vec<Group>,
    pub by_chat: Vec<Group>,
    #[serde(default)]
    pub chat_machines: std::collections::BTreeMap<String, String>,
    pub compute: Option<MachineMinutes>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_minutes: Option<Vec<TeamMinutes>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamMinutes {
    pub name: String,
    pub minutes: crate::cloud_billing::MemberMinutes,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineMinutes {
    /// Machine minutes billing has settled this period.
    pub minutes: i64,
    pub period_start: i64,
    pub period_end: i64,
    /// Machine minutes since `settled_through`, estimated from the computer's
    /// awake time. Billing settles whole days, so today's time shows here
    /// until it does; never part of `minutes`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub estimated_minutes: i64,
    /// End of the newest settled time; the estimate starts here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_through: Option<i64>,
}

impl MachineMinutes {
    /// Settled and estimated minutes together, as shown.
    pub fn shown_minutes(&self) -> i64 {
        self.minutes.saturating_add(self.estimated_minutes.max(0))
    }
}

fn is_zero(value: &i64) -> bool {
    *value == 0
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct InternSummaryRequest {
    pub intern_id: String,
    pub cloud_only: bool,
    pub since: Option<DateTime<Utc>>,
    pub until: Option<DateTime<Utc>>,
}

#[cfg(test)]
mod machine_minutes_tests {
    use super::*;

    #[test]
    fn machine_minutes_parse_across_versions() {
        // A server without the estimate still parses, with nothing estimated.
        let old: MachineMinutes =
            serde_json::from_str(r#"{"minutes":12,"periodStart":1,"periodEnd":2}"#).unwrap();
        assert_eq!(old.estimated_minutes, 0);
        assert_eq!(old.settled_through, None);
        assert_eq!(old.shown_minutes(), 12);
        // An older desktop reads only the settled minutes it knows.
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Before {
            minutes: i64,
            period_start: i64,
            period_end: i64,
        }
        let new = MachineMinutes {
            minutes: 12,
            period_start: 1,
            period_end: 2,
            estimated_minutes: 35,
            settled_through: Some(1),
        };
        let json = serde_json::to_value(&new).unwrap();
        assert_eq!(json["estimatedMinutes"], 35);
        let before: Before = serde_json::from_value(json).unwrap();
        assert_eq!(
            (before.minutes, before.period_start, before.period_end),
            (12, 1, 2)
        );
        assert_eq!(new.shown_minutes(), 47);
    }
}
