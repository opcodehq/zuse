//! Device-owned review runs. The proprietary reviewer stays behind a process boundary.
//! Results are published to GitHub as a pull request review; Zuse keeps only run state.
use serde::{Deserialize, Serialize};

pub mod plan;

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
    Posting,
    Complete,
    Incomplete,
    Failed,
    Cancelled,
}
impl ReviewStage {
    pub fn active(self) -> bool {
        matches!(
            self,
            Self::Queued | Self::Fetching | Self::Reviewing | Self::Verifying | Self::Posting
        )
    }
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
    /// Findings posted to GitHub, the count the `Zuse Review` check reports.
    pub findings: usize,
    /// Hypotheses with inconclusive or invalid evidence, never posted inline.
    #[serde(default)]
    pub unresolved: usize,
    pub error: Option<String>,
    /// Latest progress lines from the reviewer, oldest first. Bounded and cleared on finish.
    #[serde(default)]
    pub activity: Vec<String>,
    /// The GitHub review this run published.
    #[serde(default)]
    pub review_url: Option<String>,
    /// The engine's record of which findings it handed to GitHub, taken from the review plan
    /// before it is deleted. `None` for runs from before this record existed, or when no plan
    /// was handed over; then Medium-or-worse counts as posted, the reviewer's rule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub posted_findings: Option<Vec<String>>,
    /// The key in the posted review's marker ([`review_marker_tag`]), which tells this run's
    /// review on GitHub from one another computer posted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_key: Option<String>,
    /// Started by the engine for a new pull request or a push, not by a person.
    #[serde(default)]
    pub automatic: bool,
}

/// What automatic review is doing for one pull request (`GetAutoReview`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AutoReviewPhase {
    /// Nothing to say beyond the latest run.
    #[default]
    Idle,
    /// A review or a fix is due; `reason` says what it waits for.
    Waiting,
    /// A review or a fix is due but can't run here; `reason` says why.
    Skipped,
    /// The latest findings were sent to the chat, which is working on them.
    Fixing,
    /// The chat finished that work without pushing a commit.
    NotFixed,
    /// Findings are still open after the last allowed round.
    Stopped,
    /// The review after a round of fixes found nothing open.
    Resolved,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoReviewStatus {
    /// The settings that apply to this pull request's repository.
    pub auto_review: bool,
    pub fix_review_findings: bool,
    pub phase: AutoReviewPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Rounds of fixes sent to the chat since the findings were last clear.
    pub round: usize,
    pub max_rounds: usize,
}

/// How serious a finding is, worst first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FindingSeverity {
    Critical,
    High,
    Medium,
    Low,
}
impl FindingSeverity {
    /// Unknown severities read as Low, the least serious.
    pub fn parse(text: &str) -> Self {
        match text {
            "critical" => Self::Critical,
            "high" => Self::High,
            "medium" => Self::Medium,
            _ => Self::Low,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Critical => "Critical",
            Self::High => "High",
            Self::Medium => "Medium",
            Self::Low => "Low",
        }
    }
}
/// Which version of the file a finding's lines refer to: `old` is the PR's base (the diff's
/// left side), `new` its head (the right side).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FindingSide {
    Old,
    New,
}
/// One verified finding, decided by the engine from the reviewer's report and the review it
/// handed to GitHub. Clients render it as is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewFinding {
    /// Matches the `zuse-finding:<id>` marker in the posted inline comment.
    pub id: String,
    pub title: String,
    pub severity: FindingSeverity,
    pub path: String,
    pub side: FindingSide,
    pub start_line: u32,
    pub end_line: u32,
    /// Posted to GitHub as an inline comment. Only posted findings have a thread, so only
    /// they count as open and can be resolved.
    pub posted: bool,
}
/// GetCodeReview: a run plus its findings, worst first. Findings are empty until a report
/// exists.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewDetail {
    pub run: ReviewRun,
    /// The summary's first sentence, at most 120 characters; empty without a summary.
    pub headline: String,
    pub findings: Vec<ReviewFinding>,
}

/// The reviewer's summary cut to its first sentence, kept short.
pub fn headline(summary: &str) -> String {
    let text = summary.split_whitespace().collect::<Vec<_>>().join(" ");
    let first = text
        .char_indices()
        .find(|&(i, ch)| {
            matches!(ch, '.' | '!' | '?')
                && text[i + 1..].chars().next().is_none_or(char::is_whitespace)
        })
        .map_or(text.as_str(), |(i, _)| &text[..=i]);
    if first.chars().count() > 120 {
        let cut: String = first.chars().take(119).collect();
        format!("{}…", cut.trim_end())
    } else {
        first.to_owned()
    }
}

/// The marker a posted review's body carries: `<!-- zuse-review:<key> -->`. The key makes
/// posting idempotent; the review plan's invariants require it.
pub fn review_marker_tag(key: &str) -> String {
    format!("<!-- zuse-review:{key} -->")
}

/// The key in a review body's [`review_marker_tag`].
pub fn review_marker(body: &str) -> Option<&str> {
    let key = body.split_once("<!-- zuse-review:")?.1;
    let key = key.split_once("-->")?.0.trim();
    (!key.is_empty()).then_some(key)
}

/// The marker each posted inline comment carries: `<!-- zuse-finding:<id> -->`.
/// [`finding_marker`] reads it back.
pub fn finding_marker_tag(id: &str) -> String {
    format!("<!-- zuse-finding:{id} -->")
}

/// The finding ID in a comment's `<!-- zuse-finding:<id> -->` marker. IDs are
/// `[A-Za-z0-9_-]`, at most 128 characters. The one parser for the marker: the engine uses it
/// for the review it posts and for the PR's GitHub threads.
pub fn finding_marker(body: &str) -> Option<&str> {
    let rest = body.split_once("zuse-finding:")?.1;
    let end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        .unwrap_or(rest.len());
    let mut id = &rest[..end];
    // `<!-- zuse-finding:abc-->` closes the comment without a space.
    if rest[end..].starts_with('>') {
        id = id.strip_suffix("--").unwrap_or(id);
    }
    (!id.is_empty() && id.len() <= 128).then_some(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn finding_markers_keep_dashes_and_stop_at_the_comment_end() {
        for (body, id) in [
            (
                "### Retry\n\n<!-- zuse-finding:finding-retry -->",
                Some("finding-retry"),
            ),
            ("x <!-- zuse-finding:f_2 --> trailing", Some("f_2")),
            ("<!-- zuse-finding:a-b-->", Some("a-b")),
            ("zuse-finding:abc\nmore", Some("abc")),
            ("<!-- zuse-finding: -->", None),
            ("no marker here", None),
        ] {
            assert_eq!(finding_marker(body), id, "{body}");
        }
        assert_eq!(
            finding_marker(&format!("zuse-finding:{}", "a".repeat(129))),
            None
        );
    }
    #[test]
    fn marker_writers_round_trip_through_the_parser() {
        for id in ["f1", "finding-retry", &"a".repeat(128)] {
            let body = format!("### Title\n\n{}", finding_marker_tag(id));
            assert_eq!(finding_marker(&body), Some(id));
        }
        assert_eq!(review_marker_tag("k"), "<!-- zuse-review:k -->");
        assert_eq!(
            review_marker(&format!("Summary.\n\n{}", review_marker_tag("k"))),
            Some("k")
        );
        assert_eq!(review_marker("Summary."), None);
    }
}
