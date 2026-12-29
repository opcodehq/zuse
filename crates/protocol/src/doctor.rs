//! What `zuse doctor` found out about one installation, as any client shows
//! it. The computer that ran the checks writes the texts, in the language it
//! was asked for, so a client can show checks it has never heard of.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Status {
    Fine,
    Warning,
    Problem,
}

/// One line of the report. Its texts name no person, folder, computer or key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    /// Stable, for scripts: `engine`, `agent-codex`.
    pub id: String,
    pub status: Status,
    pub title: String,
    pub detail: String,
    /// What to do about a warning or a problem.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub version: String,
    pub os: String,
    pub arch: String,
    pub checks: Vec<Check>,
}

impl Report {
    pub fn count(&self, status: Status) -> usize {
        self.checks
            .iter()
            .filter(|check| check.status == status)
            .count()
    }
}
