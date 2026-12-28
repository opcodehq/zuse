//! Recorded usage is separate from context occupancy and live plan allowances.
use crate::usage_prices::CustomPrices;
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
    /// Prices the user set. `None` from an engine that cannot keep any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_prices: Option<CustomPrices>,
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
impl SessionSort {
    /// The order sessions are listed in, within one computer and across several.
    pub fn compare(self, a: &Group, b: &Group) -> std::cmp::Ordering {
        match self {
            Self::Tokens => b.summary.tokens.total().cmp(&a.summary.tokens.total()),
            Self::Cost => b
                .summary
                .cost_usd
                .unwrap_or(0.)
                .total_cmp(&a.summary.cost_usd.unwrap_or(0.)),
            Self::LastActive => b.ended_at.cmp(&a.ended_at),
        }
        .then_with(|| a.key.cmp(&b.key))
    }
}

impl Group {
    fn absorb(&mut self, other: &Self) {
        self.summary.add(&other.summary);
        // `None` sorts first, so a plain `min` would lose a known start.
        self.started_at = [self.started_at, other.started_at]
            .into_iter()
            .flatten()
            .min();
        self.ended_at = self.ended_at.max(other.ended_at);
        for id in &other.source_ids {
            if !self.source_ids.contains(id) {
                self.source_ids.push(id.clone());
            }
        }
    }
}

/// Rows with the same key added together, in key order.
fn merge_groups(groups: impl Iterator<Item = Group>) -> Vec<Group> {
    let mut merged = std::collections::BTreeMap::<String, Group>::new();
    for group in groups {
        match merged.entry(group.key.clone()) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(group);
            }
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                entry.get_mut().absorb(&group);
            }
        }
    }
    merged.into_values().collect()
}

impl Overview {
    /// One report over several computers, each given with its device id. The
    /// computers' records are taken as disjoint. `None` without a report.
    pub fn merge(reports: &[(&str, &Overview)]) -> Option<Overview> {
        let (_, first) = reports.first()?;
        if reports.len() == 1 {
            return Some((*first).clone());
        }
        let rows = |pick: fn(&Overview) -> &Vec<Group>| {
            merge_groups(reports.iter().flat_map(|(_, report)| pick(report).clone()))
        };
        // Projects are keyed by their folder, which differs between computers.
        // They are matched by name, unless a computer has several of that name.
        let mut shared_names = std::collections::HashSet::new();
        for (_, report) in reports {
            for projects in [&report.by_project, &report.previous_by_project] {
                let mut seen = std::collections::HashSet::new();
                for project in projects {
                    if !seen.insert(project.label.as_str()) {
                        shared_names.insert(project.label.as_str());
                    }
                }
            }
        }
        let projects = |pick: fn(&Overview) -> &Vec<Group>| {
            merge_groups(reports.iter().flat_map(|(device, report)| {
                let shared_names = &shared_names;
                pick(report).iter().cloned().map(move |mut project| {
                    project.key = if shared_names.contains(project.label.as_str()) {
                        format!("{device}:{}", project.key)
                    } else {
                        project.label.clone()
                    };
                    project
                })
            }))
        };
        let mut summary = Summary::default();
        let mut previous: Option<Summary> = None;
        let mut sources = std::collections::BTreeMap::<String, SourceStatus>::new();
        for (_, report) in reports {
            summary.add(&report.summary);
            if let Some(prior) = &report.previous_summary {
                previous.get_or_insert_with(Summary::default).add(prior);
            }
            for source in &report.sources {
                match sources.get_mut(&source.id) {
                    None => {
                        sources.insert(source.id.clone(), source.clone());
                    }
                    Some(known) => {
                        known.detected |= source.detected;
                        known.record_count += source.record_count;
                        known.paths.extend(source.paths.iter().cloned());
                        if known.warning.is_none() {
                            known.warning.clone_from(&source.warning);
                        }
                    }
                }
            }
        }
        let previous_sessions: Vec<usize> = reports
            .iter()
            .filter_map(|(_, report)| report.previous_session_count)
            .collect();
        Some(Overview {
            bucket: first.bucket.clone(),
            generated_at: reports
                .iter()
                .map(|(_, report)| report.generated_at)
                .min()
                .unwrap_or(first.generated_at),
            summary,
            session_count: reports.iter().map(|(_, report)| report.session_count).sum(),
            previous_summary: previous,
            previous_session_count: (!previous_sessions.is_empty())
                .then(|| previous_sessions.iter().sum()),
            groups: rows(|report| &report.groups),
            by_source: rows(|report| &report.by_source),
            by_model: rows(|report| &report.by_model),
            by_project: projects(|report| &report.by_project),
            previous_by_source: rows(|report| &report.previous_by_source),
            previous_by_model: rows(|report| &report.previous_by_model),
            previous_by_project: projects(|report| &report.previous_by_project),
            sources: sources.into_values().collect(),
            // The first computer's price stands for a model priced on several.
            custom_prices: reports
                .iter()
                .rev()
                .filter_map(|(_, report)| report.custom_prices.clone())
                .reduce(|mut all, nearer| {
                    all.extend(nearer);
                    all
                }),
        })
    }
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
mod merge_tests {
    use super::*;

    fn group(key: &str, label: &str, tokens: u64, cost: Option<f64>) -> Group {
        Group {
            key: key.into(),
            label: label.into(),
            started_at: None,
            ended_at: None,
            source_ids: vec!["codex".into()],
            summary: Summary {
                tokens: TokenCounts {
                    input_tokens: tokens,
                    ..Default::default()
                },
                cost_usd: cost,
                cost_status: CostStatus::of(usize::from(cost.is_some()), 1),
                record_count: 1,
                possible_duplicate_count: 0,
            },
        }
    }
    fn report(days: Vec<Group>, projects: Vec<Group>) -> Overview {
        let mut summary = Summary::default();
        for day in &days {
            summary.add(&day.summary);
        }
        Overview {
            bucket: "daily".into(),
            generated_at: Utc::now(),
            summary,
            session_count: 2,
            previous_summary: None,
            previous_session_count: None,
            groups: days,
            by_source: vec![],
            by_model: vec![],
            by_project: projects,
            previous_by_source: vec![],
            previous_by_model: vec![],
            previous_by_project: vec![],
            sources: vec![],
            custom_prices: None,
        }
    }

    #[test]
    fn computers_add_up_by_day_and_project() {
        let laptop = report(
            vec![
                group("2026-12-02", "2026-12-02", 5, Some(1.)),
                group("2026-12-03", "2026-12-03", 7, Some(2.)),
            ],
            vec![
                group("/home/a/zuse", "zuse", 6, Some(1.)),
                group("/home/a/web", "web", 3, None),
                group("/home/a/old/web", "web", 3, None),
            ],
        );
        let studio = report(
            vec![
                group("2026-12-01", "2026-12-01", 1, None),
                group("2026-12-03", "2026-12-03", 10, Some(4.)),
            ],
            vec![
                group("/Users/a/zuse", "zuse", 8, Some(3.)),
                group("/Users/a/web", "web", 3, None),
            ],
        );
        let all = Overview::merge(&[("laptop", &laptop), ("studio", &studio)]).unwrap();
        let days: Vec<_> = all
            .groups
            .iter()
            .map(|day| (day.key.as_str(), day.summary.tokens.total()))
            .collect();
        assert_eq!(
            days,
            [("2026-12-01", 1), ("2026-12-02", 5), ("2026-12-03", 17)]
        );
        assert_eq!(all.summary.tokens.total(), 23);
        assert_eq!(all.summary.cost_usd, Some(7.));
        assert_eq!(all.summary.cost_status, CostStatus::Partial);
        assert_eq!(all.session_count, 4);
        assert_eq!(all.previous_summary, None);
        assert_eq!(all.previous_session_count, None);
        // One "zuse"; "web" names two folders on the laptop, so none are joined.
        let zuse: Vec<_> = all
            .by_project
            .iter()
            .filter(|p| p.label == "zuse")
            .collect();
        assert_eq!(zuse.len(), 1);
        assert_eq!(zuse[0].summary.tokens.total(), 14);
        assert_eq!(
            all.by_project.iter().filter(|p| p.label == "web").count(),
            3
        );

        assert_eq!(Overview::merge(&[("laptop", &laptop)]), Some(laptop));
        assert_eq!(Overview::merge(&[]), None);
    }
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
