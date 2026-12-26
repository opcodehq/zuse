//! Work the engine carries out across several pull requests: restacking a
//! stack, and merging pull requests in order through a queue. The engine owns
//! both; clients render these types and send the requests below.
use crate::ChangeRequestMergeMethod;
use serde::{Deserialize, Serialize};

/// The host manages stacks and serves a merge queue.
pub const CAPABILITY: &str = "pull-request-flows-v1";

/// `GetPullRequestStack`, `RestackPullRequests` and the queue's requests all
/// name a pull request; `chat_id` says which checkout to work from first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestRequest {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
}

/// `StartStackedPullRequest`: open a draft pull request on top of `url`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartStackedPullRequest {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartedPullRequest {
    pub chat_id: String,
    pub branch: String,
    /// Absent when GitHub didn't open it, which `refused` explains: the branch
    /// and its chat are there all the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
}

/// `AddToMergeQueue` for one pull request, `MergePullRequestStack` for all of
/// a stack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeQueueRequest {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
    pub method: ChangeRequestMergeMethod,
}

/// Who merges queued pull requests.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MergeService {
    /// This engine updates and merges them in order.
    #[default]
    Zuse,
    /// The base branch requires GitHub's own merge queue.
    Github,
}

/// One pull request of a stack, and whether it still sits on the one below.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PullRequestStackEntry {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub head_ref_name: String,
    pub base_ref_name: String,
    pub is_draft: bool,
    /// Why it must be rebased, e.g. "#12 below it changed". Absent when it
    /// already contains the one below.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub needs_restack: Option<String>,
}

/// A stack as GitHub models it: an ordered chain on one base branch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PullRequestStack {
    pub repository: String,
    /// The branch the whole stack merges into.
    pub base: String,
    /// Top first, like [`crate::ChangeRequestDetail::stack`]. A pull request
    /// that isn't stacked is its only entry.
    pub entries: Vec<PullRequestStackEntry>,
    pub merge_service: MergeService,
    /// How the repository merges unless told otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merge_method: Option<ChangeRequestMergeMethod>,
}

impl PullRequestStack {
    /// What a restack finished no longer needs one, before the stack is read
    /// again.
    pub fn restacked(&mut self, restack: &Restack) {
        for pr in &mut self.entries {
            if restack
                .items
                .iter()
                .any(|item| item.url == pr.url && item.step == RestackStep::Done)
            {
                pr.needs_restack = None;
            }
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RestackState {
    #[default]
    Running,
    Done,
    /// Stopped at a conflict; `message` says who is resolving it.
    Conflict,
    Failed,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RestackStep {
    #[default]
    Waiting,
    Rebasing,
    Done,
    Conflict,
    /// Left alone because an earlier one stopped the restack.
    Skipped,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RestackItem {
    pub number: u64,
    pub url: String,
    pub step: RestackStep,
}

/// The latest restack of one stack.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Restack {
    pub id: String,
    pub repository: String,
    pub state: RestackState,
    /// Bottom first, the order they are rebased in.
    pub items: Vec<RestackItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The chat a conflict was handed to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MergeQueueState {
    #[default]
    Queued,
    Updating,
    WaitingForChecks,
    /// Ready except for a person: a review. It doesn't hold up the others.
    WaitingForReview,
    Merging,
    Merged,
    Removed,
}

impl MergeQueueState {
    pub fn finished(self) -> bool {
        matches!(self, Self::Merged | Self::Removed)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Queued => "Queued",
            Self::Updating => "Updating",
            Self::WaitingForChecks => "Waiting on checks",
            Self::WaitingForReview => "Awaiting review",
            Self::Merging => "Merging",
            Self::Merged => "Merged",
            Self::Removed => "Left the queue",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeQueueEntry {
    pub url: String,
    pub repository: String,
    pub number: u64,
    pub title: String,
    #[serde(default)]
    pub head_ref_name: String,
    /// The commit it was last seen at: why it left is about that one.
    #[serde(default)]
    pub head_ref_oid: String,
    pub state: MergeQueueState,
    /// 1-based place among the repository's unfinished entries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<usize>,
    /// Why it was removed, or what it is waiting on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub method: ChangeRequestMergeMethod,
    #[serde(default)]
    pub service: MergeService,
    /// Shared by the entries one "Merge stack" added.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stack: Option<String>,
    pub added_at: i64,
    pub updated_at: i64,
}

/// `WatchPullRequestFlows`: everything this engine is doing, as it changes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PullRequestFlows {
    pub restacks: Vec<Restack>,
    /// In queue order, finished entries last.
    pub queue: Vec<MergeQueueEntry>,
}

impl PullRequestFlows {
    pub fn queued(&self, url: &str) -> Option<&MergeQueueEntry> {
        self.queue.iter().find(|entry| entry.url == url)
    }

    /// The latest restack that touched `url`.
    pub fn restack(&self, url: &str) -> Option<&Restack> {
        self.restacks
            .iter()
            .filter(|restack| restack.items.iter().any(|item| item.url == url))
            .max_by_key(|restack| restack.updated_at)
    }

    /// The latest restack that touched any of the stack `url` is in: one that
    /// starts higher up doesn't list the pull requests below it.
    pub fn stack_restack(&self, stack: Option<&PullRequestStack>, url: &str) -> Option<&Restack> {
        stack
            .into_iter()
            .flat_map(|stack| &stack.entries)
            .map(|pr| pr.url.as_str())
            .chain([url])
            .filter_map(|url| self.restack(url))
            .max_by_key(|restack| restack.updated_at)
    }
}
