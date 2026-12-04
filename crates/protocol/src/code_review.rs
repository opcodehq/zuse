//! Device-owned review runs. The proprietary reviewer stays behind a process boundary.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartReview {
    /// Client-minted UUID; retrying admission never starts a second review.
    pub request_id: String,
    pub url: String,
    pub backend: ReviewBackend,
    pub account_id: Option<String>,
    pub model: Option<String>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReviewBackend {
    Codex,
    Claude,
}
impl ReviewBackend {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReviewStage {
    Queued,
    Fetching,
    Reviewing,
    Verifying,
    Complete,
    Incomplete,
    Failed,
    Cancelled,
}
impl ReviewStage {
    pub fn active(self) -> bool {
        matches!(
            self,
            Self::Queued | Self::Fetching | Self::Reviewing | Self::Verifying
        )
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReviewDisposition {
    Open,
    Resolved,
    Irrelevant,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewRun {
    pub id: String,
    pub request: StartReview,
    pub stage: ReviewStage,
    pub created_at: i64,
    pub updated_at: i64,
    pub head: Option<String>,
    pub summary: Option<String>,
    pub findings: usize,
    pub error: Option<String>,
    pub triage: BTreeMap<String, ReviewDisposition>,
}
