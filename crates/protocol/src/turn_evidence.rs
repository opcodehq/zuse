//! What backs up a finished turn: the commands and tests it ran, how they
//! ended, and the images it captured. The engine derives this from the turn's
//! own transcript; the agent is never asked for it. Clients render it as is.

use serde::{Deserialize, Serialize};

/// `GetTurnEvidence {chatId, entryIds}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnEvidenceParams {
    pub chat_id: String,
    pub entry_ids: Vec<String>,
}

/// Entries one `GetTurnEvidence` call may name.
pub const MAX_EVIDENCE_ENTRIES: usize = 100;

/// Evidence for one finished turn, shown under its last reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnEvidence {
    /// The reply this belongs under.
    pub entry_id: String,
    pub outcome: EvidenceOutcome,
    /// Summed over the latest run of each test command that reported counts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tests: Option<TestCounts>,
    /// Tests first, then other commands, each in the order it last ran.
    /// Commands that only read files are counted in `lookups` instead.
    pub runs: Vec<EvidenceRun>,
    /// Commands that only read files or state (`ls`, `rg`, `git diff`).
    #[serde(default)]
    pub lookups: u32,
    #[serde(default)]
    pub changed_files: u32,
    /// Code changed after the last test run, so the result is older than it.
    #[serde(default)]
    pub edited_after_tests: bool,
    #[serde(default)]
    pub images: Vec<EvidenceImage>,
}

/// The one thing to say first about a turn. A newer engine's outcome reads as
/// `Unknown`, which claims nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EvidenceOutcome {
    TestsPassed,
    TestsFailed,
    /// Tests started, and the turn ended without their result.
    TestsUnfinished,
    /// Files changed and commands ran, but no tests.
    NoTests,
    /// Files changed and nothing ran.
    NothingRan,
    /// Commands ran and no files changed, so no tests were expected.
    CommandsOnly,
    /// Only images to show.
    ImagesOnly,
    /// Part of the turn (a subagent's) could not be read, so nothing is
    /// claimed about what didn't run.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TestCounts {
    pub passed: u32,
    pub failed: u32,
    #[serde(default)]
    pub skipped: u32,
}

impl TestCounts {
    pub fn add(&mut self, other: Self) {
        self.passed = self.passed.saturating_add(other.passed);
        self.failed = self.failed.saturating_add(other.failed);
        self.skipped = self.skipped.saturating_add(other.skipped);
    }
    pub fn is_empty(self) -> bool {
        self == Self::default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EvidenceKind {
    Tests,
    Command,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EvidenceStatus {
    Passed,
    Failed,
    /// Left running in the background; its result is not part of the turn.
    Background,
    /// The turn ended first.
    Unfinished,
}

/// One command the turn ran. Repeats of a command are one run, the latest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceRun {
    /// The tool call's part id.
    pub id: String,
    pub command: String,
    pub kind: EvidenceKind,
    pub status: EvidenceStatus,
    /// Known only when the agent's CLI reports it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tests: Option<TestCounts>,
    /// How many times it ran in the turn, this one included.
    pub attempts: u32,
    /// Short output kept in the transcript itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// Reference for `FetchToolBlob`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_bytes: Option<u64>,
}

/// An image the turn captured or produced, readable with `ReadAttachmentChunk`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceImage {
    pub id: String,
    pub path: String,
    pub name: String,
    pub mime_type: String,
    /// A tool's capture rather than a picture the agent was asked for.
    /// Clients show it here instead of inline once the turn has finished.
    #[serde(default)]
    pub capture: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_outcome_from_a_newer_engine_claims_nothing() {
        let outcome: EvidenceOutcome = serde_json::from_str("\"coverageDropped\"").unwrap();
        assert_eq!(outcome, EvidenceOutcome::Unknown);
    }
}
