//! Run groups: one prompt sent to several agents or models at once, each in
//! its own chat and worktree cut from the same commit. The engine hosting the
//! project owns the group; clients draw it from `WatchRunGroups`.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{Chat, ChatConfig};

pub const MIN_CANDIDATES: usize = 2;
pub const MAX_CANDIDATES: usize = 5;

/// `StartRunGroup` params. Every id is minted by the client, so a retry after
/// a lost reply finds the group it already started.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartRunGroup {
    pub group_id: String,
    pub space_id: String,
    pub prompt: String,
    /// Absolute paths already uploaded to this engine.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<String>,
    /// Branch or commit every worktree starts from; the project folder's
    /// current commit when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// Options for the first run only, on top of each pick's own.
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub run_options: serde_json::Map<String, serde_json::Value>,
    pub picks: Vec<RunGroupPick>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunGroupPick {
    pub chat_id: String,
    pub config: ChatConfig,
}

/// `ResolveRunGroup` params: keep one candidate, or none of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveRunGroup {
    pub group_id: String,
    #[serde(default)]
    pub winner: Option<String>,
}

/// `ReopenRunGroup` params: undo a choice. The reply is the open `RunGroup`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReopenRunGroup {
    pub group_id: String,
}

/// `ResolveRunGroup` reply. A candidate that could not be archived stays an
/// ordinary open thread.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunGroupResolved {
    pub group: RunGroup,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_archived: Vec<RunGroupArchiveFailure>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunGroupArchiveFailure {
    pub chat_id: String,
    pub error: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RunGroupState {
    /// The candidates can be compared, followed up and chosen from.
    Open,
    /// One candidate was kept (`winner`); the others are archived.
    Kept,
    /// None was kept; all are archived.
    Closed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunGroup {
    pub id: String,
    pub space_id: String,
    pub prompt: String,
    /// The commit every candidate's worktree starts from.
    pub base: String,
    pub state: RunGroupState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub winner: Option<String>,
    /// The candidate whose chat stands for the group in thread lists. Every
    /// candidate is a thread of its own; lists leave the others out while the
    /// group is open (`listed_under`).
    pub lead: String,
    pub members: Vec<RunGroupMember>,
    pub created_at: DateTime<Utc>,
}

impl RunGroup {
    pub fn is_open(&self) -> bool {
        self.state == RunGroupState::Open
    }

    pub fn member(&self, chat_id: &str) -> Option<&RunGroupMember> {
        self.members.iter().find(|m| m.chat_id == chat_id)
    }
}

/// The open group `chat_id` is a candidate of.
pub fn open_group<'a>(groups: &'a [RunGroup], chat_id: &str) -> Option<&'a RunGroup> {
    groups
        .iter()
        .find(|group| group.is_open() && group.member(chat_id).is_some())
}

/// The chat whose row stands for `chat_id` while its group is open, when that
/// is another one.
pub fn listed_under<'a>(groups: &'a [RunGroup], chat_id: &str) -> Option<&'a str> {
    open_group(groups, chat_id)
        .map(|group| group.lead.as_str())
        .filter(|lead| *lead != chat_id)
}

/// The candidate `chat_id` was, after its group's choice: these share a title
/// and are told apart by model.
pub fn past_candidate<'a>(groups: &'a [RunGroup], chat_id: &str) -> Option<&'a RunGroupMember> {
    groups
        .iter()
        .filter(|group| !group.is_open())
        .find_map(|group| group.member(chat_id))
}

/// A group's candidates that still exist, in the order they were picked.
pub fn candidates<'a>(
    group: &'a RunGroup,
    chats: &'a [Chat],
) -> impl Iterator<Item = (&'a RunGroupMember, &'a Chat)> {
    group.members.iter().filter_map(|member| {
        let chat = chats.iter().find(|chat| chat.id == member.chat_id)?;
        Some((member, chat))
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RunGroupStatus {
    #[default]
    Running,
    NeedsInput,
    Finished,
    Failed,
    /// Someone stopped the turn, or it ended without an outcome.
    Stopped,
}

impl RunGroupStatus {
    /// The agent is not working and is not waiting for an answer.
    pub fn is_settled(self) -> bool {
        !matches!(self, Self::Running | Self::NeedsInput)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunGroupMember {
    pub chat_id: String,
    pub config: ChatConfig,
    #[serde(default)]
    pub status: RunGroupStatus,
    /// Why it failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The agent's last message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Time its finished turns took.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<i64>,
    /// Recorded cost, when its usage has a price.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    /// Changes against the group's base. Absent until a turn ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<RunGroupChanges>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunGroupChanges {
    pub files: u32,
    pub additions: u32,
    pub deletions: u32,
}
