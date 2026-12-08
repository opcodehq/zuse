//! The review plan: the exact GitHub review the reviewer hands over for Zuse to post as the
//! Zuse GitHub App. The reviewer writes it (`--publish-plan <file>`), the engine reads it and
//! sends it to Zuse Cloud, and Cloud checks [`ReviewPlan::validate`] before posting.
//!
//! The reviewer is a separate program that doesn't link this crate, so the format is pinned by
//! a golden fixture instead: `crates/protocol/tests/fixtures/review-plan-v1.json` here and a
//! byte-identical copy in the reviewer's tests. Change both together, with [`PLAN_VERSION`].
use super::{finding_marker, finding_marker_tag, review_marker_tag};
use serde::{Deserialize, Serialize};

/// The only plan version understood.
pub const PLAN_VERSION: u32 = 1;
/// Inline comments per review; the reviewer posts one per Medium-or-worse finding.
pub const MAX_COMMENTS: usize = 50;
/// Largest review body, in bytes.
pub const MAX_BODY: usize = 64 * 1024;
/// Largest inline comment body, in bytes.
pub const MAX_COMMENT_BODY: usize = 16 * 1024;
/// Largest check summary, in bytes. GitHub caps a check run's summary at 65535 characters.
pub const MAX_SUMMARY: usize = 60_000;
/// Longest check title, in bytes.
pub const MAX_TITLE: usize = 100;
/// Longest comment path, in bytes.
pub const MAX_PATH: usize = 1024;

/// `{version, repository, number, head, key, review, check}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewPlan {
    pub version: u32,
    /// `owner/name`.
    pub repository: String,
    /// The pull request number.
    pub number: u64,
    /// The reviewed head commit, 40 lowercase hex characters.
    pub head: String,
    /// The review's idempotency key, 64 lowercase hex characters; see [`review_marker_tag`].
    pub key: String,
    pub review: PlanReview,
    pub check: PlanCheck,
}

/// The body of GitHub's "create a review" request, posted as is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanReview {
    /// Must equal the plan's `head`.
    pub commit_id: String,
    pub event: PlanEvent,
    pub body: String,
    pub comments: Vec<PlanComment>,
}

/// Plain comment reviews only: never approvals or change requests.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlanEvent {
    #[serde(rename = "COMMENT")]
    Comment,
}

/// One inline comment. Single-line comments omit `start_line` and `start_side`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanComment {
    /// Repository-relative path.
    pub path: String,
    /// The last line of the range.
    pub line: u64,
    pub side: PlanSide,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_line: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_side: Option<PlanSide>,
    /// Ends with the finding's [`finding_marker_tag`].
    pub body: String,
}

/// The diff side a comment's lines are on: `LEFT` is the base, `RIGHT` the head.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlanSide {
    #[serde(rename = "LEFT")]
    Left,
    #[serde(rename = "RIGHT")]
    Right,
}

/// The `Zuse Review` check run recorded on the reviewed commit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanCheck {
    pub title: String,
    /// The review body without its marker.
    pub summary: String,
    /// The number of inline comments.
    pub findings: usize,
}

/// The first rule a plan breaks. Callers outside the device report them all as one error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanError {
    Version,
    /// Not `owner/name` with GitHub-safe components.
    Repository,
    Number,
    /// `head` isn't 40 lowercase hex characters.
    Head,
    /// `key` isn't 64 lowercase hex characters.
    Key,
    /// `commit_id` isn't the plan's `head`.
    CommitId,
    /// The review body is too large, contains NUL, or lacks its `zuse-review:` marker.
    Body,
    TooManyComments,
    /// `check.findings` isn't the number of comments.
    FindingCount,
    CheckTitle,
    CheckSummary,
    /// The comment at this index has a bad path, line range, side or body (including a
    /// missing `zuse-finding:` marker).
    Comment(usize),
    /// The comment at this index repeats an earlier comment's finding.
    DuplicateFinding(usize),
}

impl std::fmt::Display for PlanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let rule = match self {
            Self::Version => "unsupported version".to_owned(),
            Self::Repository => "invalid repository".to_owned(),
            Self::Number => "invalid pull request number".to_owned(),
            Self::Head => "invalid head commit".to_owned(),
            Self::Key => "invalid review key".to_owned(),
            Self::CommitId => "review isn't pinned to the head commit".to_owned(),
            Self::Body => "invalid review body".to_owned(),
            Self::TooManyComments => format!("more than {MAX_COMMENTS} comments"),
            Self::FindingCount => "check count doesn't match the comments".to_owned(),
            Self::CheckTitle => "invalid check title".to_owned(),
            Self::CheckSummary => "invalid check summary".to_owned(),
            Self::Comment(i) => format!("invalid comment {i}"),
            Self::DuplicateFinding(i) => format!("comment {i} repeats a finding"),
        };
        write!(f, "invalid review plan: {rule}")
    }
}

impl std::error::Error for PlanError {}

fn hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn clean_text(value: &str, max: usize) -> bool {
    value.len() <= max && !value.contains('\0')
}

fn repository_component(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 100
        && value != "."
        && value != ".."
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

impl PlanComment {
    /// The finding this comment is for, from its marker.
    pub fn finding(&self) -> Option<&str> {
        finding_marker(&self.body)
    }

    fn valid(&self) -> bool {
        !self.path.is_empty()
            && self.path.len() <= MAX_PATH
            && !self.path.starts_with('/')
            && !self.path.chars().any(char::is_control)
            && self.line >= 1
            && self
                .start_line
                .is_none_or(|start| start >= 1 && start < self.line)
            && self
                .start_side
                .is_none_or(|side| side == self.side && self.start_line.is_some())
            && clean_text(&self.body, MAX_COMMENT_BODY)
            // The marker must be in its written form, not just parseable.
            && self
                .finding()
                .is_some_and(|id| self.body.contains(&finding_marker_tag(id)))
    }
}

impl ReviewPlan {
    /// The marker the review body carries, also how an earlier post of it is found.
    pub fn marker(&self) -> String {
        review_marker_tag(&self.key)
    }

    /// The finding IDs GitHub gets an inline comment (and so a thread) for, in comment order.
    pub fn posted_findings(&self) -> impl Iterator<Item = &str> {
        self.review.comments.iter().filter_map(PlanComment::finding)
    }

    /// Only a Zuse Review shape is valid: a plain comment review pinned to the head and
    /// carrying its markers, so the App can't be used to post arbitrary approvals or text.
    /// Returns the repository's `(owner, name)`.
    pub fn validate(&self) -> Result<(&str, &str), PlanError> {
        let fail = |error: PlanError, ok: bool| if ok { Ok(()) } else { Err(error) };
        fail(PlanError::Version, self.version == PLAN_VERSION)?;
        let (owner, name) = self
            .repository
            .split_once('/')
            .filter(|(a, b)| repository_component(a) && repository_component(b))
            .ok_or(PlanError::Repository)?;
        fail(
            PlanError::Number,
            (1..=1_000_000_000).contains(&self.number),
        )?;
        fail(PlanError::Head, hex(&self.head, 40))?;
        fail(PlanError::Key, hex(&self.key, 64))?;
        fail(PlanError::CommitId, self.review.commit_id == self.head)?;
        fail(
            PlanError::Body,
            clean_text(&self.review.body, MAX_BODY) && self.review.body.contains(&self.marker()),
        )?;
        let comments = &self.review.comments;
        fail(PlanError::TooManyComments, comments.len() <= MAX_COMMENTS)?;
        fail(
            PlanError::FindingCount,
            self.check.findings == comments.len(),
        )?;
        let title = &self.check.title;
        fail(
            PlanError::CheckTitle,
            !title.trim().is_empty()
                && title.len() <= MAX_TITLE
                && !title.contains(['\n', '\r', '\0']),
        )?;
        fail(
            PlanError::CheckSummary,
            clean_text(&self.check.summary, MAX_SUMMARY),
        )?;
        for (i, comment) in comments.iter().enumerate() {
            fail(PlanError::Comment(i), comment.valid())?;
            let earlier = comments[..i]
                .iter()
                .any(|c| c.finding() == comment.finding());
            fail(PlanError::DuplicateFinding(i), !earlier)?;
        }
        Ok((owner, name))
    }
}

#[cfg(test)]
mod tests {
    // The fixture's twin is `apps/cli/tests/fixtures/review-plan-v1.json` in the reviewer's
    // repository. Keep the two files byte-identical.
    use super::*;
    use serde_json::{Value, json};

    const FIXTURE: &str = include_str!("../../tests/fixtures/review-plan-v1.json");

    fn fixture() -> Value {
        serde_json::from_str(FIXTURE).unwrap()
    }

    fn parse(value: Value) -> Result<ReviewPlan, serde_json::Error> {
        serde_json::from_value(value)
    }

    #[test]
    fn the_golden_plan_is_valid_and_round_trips_exactly() {
        let plan = parse(fixture()).unwrap();
        assert_eq!(plan.validate(), Ok(("acme", "storefront")));
        assert_eq!(serde_json::to_value(&plan).unwrap(), fixture());
        // One multi-line range on the head and one single line on the base.
        let [range, single] = &plan.review.comments[..] else {
            panic!("the fixture has two comments")
        };
        assert_eq!(
            (range.side, range.start_line, range.start_side),
            (PlanSide::Right, Some(42), Some(PlanSide::Right))
        );
        assert_eq!(
            (single.side, single.start_line, single.start_side),
            (PlanSide::Left, None, None)
        );
        let raw = &fixture()["review"]["comments"][1];
        assert!(raw.get("start_line").is_none() && raw.get("start_side").is_none());
        assert!(plan.review.body.ends_with(&plan.marker()));
        assert_eq!(
            plan.review
                .body
                .strip_suffix(&plan.marker())
                .unwrap()
                .trim_end(),
            plan.check.summary
        );
        let ids: Vec<_> = plan.posted_findings().collect();
        assert_eq!(ids.len(), 2);
        assert!(ids.iter().all(|id| hex(id, 64)));
    }

    #[test]
    fn only_zuse_review_shapes_are_valid() {
        let check = |edit: &dyn Fn(&mut Value)| {
            let mut value = fixture();
            edit(&mut value);
            parse(value).map(|plan| plan.validate().map(|_| ()))
        };
        let rejected = |edit: &dyn Fn(&mut Value), error: PlanError| {
            assert_eq!(check(edit).unwrap(), Err(error));
        };
        let malformed = |edit: &dyn Fn(&mut Value)| assert!(check(edit).is_err());
        let set = |v: &mut Value, comment: usize, field: &str, new: Value| {
            v["review"]["comments"][comment][field] = new;
        };

        malformed(&|v| v["review"]["event"] = json!("APPROVE"));
        malformed(&|v| v["review"]["event"] = json!("REQUEST_CHANGES"));
        malformed(&|v| set(v, 0, "side", json!("CENTER")));
        malformed(&|v| v["review"]["extra"] = json!(true));
        malformed(&|v| v["extra"] = json!(true));
        malformed(&|v| {
            v["review"]["comments"][0]
                .as_object_mut()
                .unwrap()
                .remove("body");
        });
        rejected(&|v| v["version"] = json!(2), PlanError::Version);
        rejected(
            &|v| v["repository"] = json!("acme/../storefront"),
            PlanError::Repository,
        );
        rejected(
            &|v| v["repository"] = json!("storefront"),
            PlanError::Repository,
        );
        rejected(&|v| v["number"] = json!(0), PlanError::Number);
        rejected(&|v| v["head"] = json!("A".repeat(40)), PlanError::Head);
        rejected(&|v| v["key"] = json!("7".repeat(63)), PlanError::Key);
        rejected(
            &|v| v["review"]["commit_id"] = json!("b".repeat(40)),
            PlanError::CommitId,
        );
        rejected(
            &|v| v["review"]["body"] = json!("Looks good to me"),
            PlanError::Body,
        );
        rejected(
            &|v| v["check"]["findings"] = json!(3),
            PlanError::FindingCount,
        );
        rejected(
            &|v| v["check"]["title"] = json!("two\nlines"),
            PlanError::CheckTitle,
        );
        rejected(&|v| v["check"]["title"] = json!(" "), PlanError::CheckTitle);
        rejected(
            &|v| v["check"]["summary"] = json!("a\0b"),
            PlanError::CheckSummary,
        );
        for (field, value) in [
            ("body", json!("no marker")),
            ("body", json!("zuse-finding:f1 without the comment form")),
            ("path", json!("/etc/passwd")),
            ("path", json!("")),
            ("line", json!(0)),
            ("start_line", json!(48)),
            ("start_side", json!("LEFT")),
        ] {
            rejected(&|v| set(v, 0, field, value.clone()), PlanError::Comment(0));
        }
        // A start side needs a start line.
        rejected(
            &|v| set(v, 1, "start_side", json!("LEFT")),
            PlanError::Comment(1),
        );
        rejected(
            &|v| {
                let body = v["review"]["comments"][0]["body"].clone();
                v["review"]["comments"][1]["body"] = body;
            },
            PlanError::DuplicateFinding(1),
        );
        rejected(
            &|v| {
                let comments: Vec<Value> = (0..=MAX_COMMENTS)
                    .map(|i| {
                        let mut c = v["review"]["comments"][1].clone();
                        c["body"] = json!(finding_marker_tag(&format!("f{i}")));
                        c
                    })
                    .collect();
                v["check"]["findings"] = json!(comments.len());
                v["review"]["comments"] = json!(comments);
            },
            PlanError::TooManyComments,
        );
        // No findings: an empty review is still a valid post.
        assert_eq!(
            check(&|v| {
                v["review"]["comments"] = json!([]);
                v["check"]["findings"] = json!(0);
            })
            .unwrap(),
            Ok(())
        );
    }
}
