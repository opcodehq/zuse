//! Reviewing a pull request. The engine keeps the comments being written, puts
//! them back on the right lines when the pull request changes, and sends them.
//! Nothing here reaches GitHub until `SendPullRequestReview`, a resolved
//! thread, or a file marked as viewed.
use crate::code_review::FindingSide;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The host keeps and sends pull request reviews.
pub const CAPABILITY: &str = "pull-request-review-v1";

/// The longest text GitHub takes in a comment or a summary, in bytes.
pub const TEXT_LIMIT: usize = 60_000;

/// `WatchPullRequestReview` and `ImportPullRequestReview`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequestReviewRequest {
    pub url: String,
}

/// One person's review of one pull request, as this host has it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PullRequestReview {
    pub url: String,
    /// Grows whenever the comments or the summary change. Sending a review
    /// names the one that was on screen.
    pub revision: i64,
    /// The newest commit GitHub has, which the comments are placed on. Empty
    /// until GitHub was read.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub head_ref_oid: String,
    /// What the signed-in account may do. Absent until GitHub has said so.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access: Option<ReviewAccess>,
    pub summary: String,
    pub drafts: Vec<ReviewDraft>,
    /// Comments of a review this account started on GitHub and hasn't sent.
    /// GitHub takes no second review until that one is sent or imported.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_on_github: Option<u32>,
    /// Files this account has viewed, by path. Absent until GitHub was read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files: Option<BTreeMap<String, FileViewed>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sending: Option<ReviewSending>,
    /// Why the last attempt to send didn't work.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<ReviewProblem>,
    /// What was sent last.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sent: Option<SentReview>,
}

impl PullRequestReview {
    pub fn draft(&self, id: &str) -> Option<&ReviewDraft> {
        self.drafts.iter().find(|draft| draft.id == id)
    }

    /// The comments sending the review now would post.
    pub fn ready(&self) -> impl Iterator<Item = &ReviewDraft> {
        self.drafts.iter().filter(|draft| draft.ready())
    }

    /// The reply being written to a thread.
    pub fn reply(&self, thread: &str) -> Option<&ReviewDraft> {
        self.drafts.iter().find(
            |draft| matches!(&draft.place, DraftPlace::Reply { thread_id } if thread_id == thread),
        )
    }

    /// Whether `id` is on its way to GitHub, and can't be changed anymore.
    pub fn is_sending(&self, id: &str) -> bool {
        self.sending
            .as_ref()
            .is_some_and(|sending| sending.drafts.iter().any(|draft| draft == id))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ReviewAccess {
    /// The account comments are posted as.
    pub login: String,
    /// Why this account can't post anything here.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked: Option<ReviewBlock>,
    /// Why it can comment but not approve or request changes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verdict_blocked: Option<ReviewBlock>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReviewBlock {
    /// GitHub doesn't let anyone approve their own pull request.
    OwnPullRequest,
    /// The conversation is locked to people with write access.
    Locked,
    Archived,
    /// The sign-in can read this repository but not write to it.
    ReadOnlySignIn,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileViewed {
    Viewed,
    /// It was viewed, and has changed since.
    #[serde(other)]
    Changed,
}

/// A comment only this host has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewDraft {
    /// Chosen by the client that wrote it, so saving it twice keeps one.
    pub id: String,
    pub body: String,
    pub place: DraftPlace,
    /// The lines or the thread it was written for are gone. It stays here with
    /// its text, and isn't sent.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub misplaced: bool,
}

impl ReviewDraft {
    pub fn ready(&self) -> bool {
        !self.misplaced && !self.body.trim().is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DraftPlace {
    Lines(DraftLines),
    #[serde(rename_all = "camelCase")]
    Reply {
        thread_id: String,
    },
}

/// Where a comment sits in the pull request's current changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftLines {
    pub path: String,
    pub side: FindingSide,
    pub start_line: u32,
    /// The last line, where the comment is shown.
    pub line: u32,
    /// The commented code, to recognize it by when it no longer fits.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub code: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReviewVerdict {
    Comment,
    Approve,
    RequestChanges,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ReviewSending {
    /// Absent when a single comment is sent by itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verdict: Option<ReviewVerdict>,
    pub drafts: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SentReview {
    /// Absent when a single comment was sent by itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verdict: Option<ReviewVerdict>,
    pub comments: u32,
    pub url: String,
    pub at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewProblem {
    pub kind: ReviewProblemKind,
    /// GitHub's own words, when it gave a reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Whichever it is, nothing was posted and every comment is still a draft.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReviewProblemKind {
    RateLimited,
    /// GitHub couldn't be reached.
    Offline,
    SignedOut,
    /// The sign-in may not do this.
    NotAllowed,
    /// The pull request has commits that weren't on screen.
    NewCommits,
    /// The review was changed somewhere else since it was on screen.
    Changed,
    /// A comment has no place in the pull request anymore.
    Misplaced,
    StartedOnGithub,
    /// The connection broke midway. What GitHub had was taken back.
    Interrupted,
    /// The connection broke at the last step, and GitHub hasn't said yet
    /// whether the review arrived. Nothing is sent again until it has.
    Unconfirmed,
    /// GitHub refused; `detail` says why.
    #[serde(other)]
    Refused,
}

/// The answer to every change below; the review itself arrives through
/// `WatchPullRequestReview`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ReviewReply {
    /// The review's revision now.
    pub revision: i64,
    /// Why it didn't work. Nothing was posted then.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<ReviewProblem>,
}

/// `EditPullRequestReview`: change what is kept here. Never reaches GitHub.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditPullRequestReview {
    pub url: String,
    pub edit: ReviewEdit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ReviewEdit {
    /// Write a comment on lines of the changes between two commits.
    Comment {
        id: String,
        body: String,
        path: String,
        side: FindingSide,
        start_line: u32,
        line: u32,
        head_ref_oid: String,
        base_ref_oid: String,
    },
    Reply {
        id: String,
        thread_id: String,
        body: String,
    },
    /// Change a comment that exists. One that was sent or removed stays gone.
    Text {
        id: String,
        body: String,
    },
    Remove {
        id: String,
    },
    /// Keep a comment by quoting it, with its code, in the summary.
    MoveToSummary {
        id: String,
    },
    Summary {
        body: String,
    },
}

/// `SendPullRequestReview`: the one request that posts comments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendPullRequestReview {
    pub url: String,
    /// The newest commit on screen. Nothing is sent when GitHub has another.
    pub head_ref_oid: String,
    pub what: ReviewSend,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ReviewSend {
    /// Every comment that has a place, with the summary.
    Review {
        verdict: ReviewVerdict,
        revision: i64,
    },
    /// One comment by itself; the others stay drafts.
    Draft { id: String },
}

/// `SetReviewThreadResolved`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetReviewThreadResolved {
    pub url: String,
    pub thread_id: String,
    pub resolved: bool,
}

/// `SetPullRequestFilesViewed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetPullRequestFilesViewed {
    pub url: String,
    pub paths: Vec<String>,
    pub viewed: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_edit_and_a_draft_have_a_flat_readable_shape() {
        let edit: EditPullRequestReview = serde_json::from_value(json!({
            "url": "u",
            "edit": {
                "kind": "comment", "id": "a", "body": "b", "path": "src/a.rs", "side": "new",
                "startLine": 3, "line": 4, "headRefOid": "h", "baseRefOid": "b"
            }
        }))
        .unwrap();
        assert!(matches!(
            edit.edit,
            ReviewEdit::Comment { start_line: 3, .. }
        ));
        let draft = ReviewDraft {
            id: "a".into(),
            body: "b".into(),
            place: DraftPlace::Reply {
                thread_id: "t".into(),
            },
            misplaced: false,
        };
        assert_eq!(
            serde_json::to_value(&draft).unwrap(),
            json!({ "id": "a", "body": "b", "place": { "kind": "reply", "threadId": "t" } })
        );
    }

    #[test]
    fn a_newer_host_may_have_reasons_this_one_does_not_know() {
        let review: PullRequestReview = serde_json::from_value(json!({
            "access": { "login": "sam", "blocked": "embargoed" },
            "problem": { "kind": "outOfPaper", "detail": "No paper" },
            "files": { "a.rs": "viewed", "b.rs": "somethingNew" }
        }))
        .unwrap();
        assert_eq!(review.access.unwrap().blocked, Some(ReviewBlock::Unknown));
        assert_eq!(review.problem.unwrap().kind, ReviewProblemKind::Refused);
        assert_eq!(review.files.unwrap()["b.rs"], FileViewed::Changed);
    }
}
