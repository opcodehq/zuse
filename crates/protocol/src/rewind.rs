//! Going back to a message you sent ("Edit from here").
//!
//! The chat's own computer removes that message and everything after it from
//! the shared history, so every device ends up with the same chat. Its files
//! and its agent go back with it, and one Undo returns all three until
//! something new is sent.

use crate::DiffFileSummary;
use serde::{Deserialize, Serialize};

/// The host can go back to an earlier message. Older hosts can't, so their
/// chats don't offer it.
pub const CAPABILITY: &str = "message-rewind-v1";

/// What going back would change: [`RewindTarget`] → [`RewindPreview`].
pub const PREVIEW_REWIND: &str = "PreviewRewind";
/// Go back: [`RewindRequest`] → [`RewindOutcome`].
pub const REWIND_CHAT: &str = "RewindChat";
/// Return to where the chat was: [`UndoRewind`] → [`RewindOutcome`].
pub const UNDO_REWIND: &str = "UndoRewind";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RewindTarget {
    pub chat_id: String,
    /// The message to edit. It goes too, with everything after it.
    pub message_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RewindRequest {
    pub chat_id: String,
    pub message_id: String,
    /// Minted by the client: asking again with the same id changes nothing.
    pub rewind_id: String,
    /// Put the files back to how they were before the message.
    #[serde(default)]
    pub restore_files: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UndoRewind {
    pub chat_id: String,
    pub rewind_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RewindPreview {
    /// The agent is working, or has work in the background, and would stop.
    pub stops_work: bool,
    pub files: RewindFiles,
}

/// The folder now, against how it was before the message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum RewindFiles {
    Unchanged,
    /// These can be put back. `files` names the first [`MAX_LISTED_FILES`],
    /// with what changed in each since the message.
    Changed {
        count: u32,
        files: Vec<DiffFileSummary>,
    },
    /// They stay as they are.
    Unavailable {
        reason: FilesReason,
    },
}

pub const MAX_LISTED_FILES: usize = 50;

/// Why the files can't be put back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FilesReason {
    /// The chat runs in the project's own folder, or outside Git.
    NotAWorktree,
    /// Another open chat uses this worktree.
    Shared,
    /// A merge or rebase is waiting for conflicts to be solved.
    Conflicts,
    /// No copy of the files from before the message is left.
    #[serde(other)]
    NoSnapshot,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RewindOutcome {
    /// Files left alone because writing them could have lost something that
    /// Zuse has no copy of.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_restored: Vec<String>,
}

/// Synced with the chat while the last rewind can still be undone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RewindMark {
    pub id: String,
    /// The last message kept, or none when the chat went back to its start.
    /// Once anything follows it, there is nothing left to undo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// Messages people sent that were removed.
    pub removed: u32,
    /// The files went back too.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub files: bool,
}

impl RewindMark {
    /// Whether a chat whose last message is `last` can still be put back.
    pub fn undoable(&self, last: Option<&str>) -> bool {
        self.after.as_deref() == last
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_newer_reason_reads_as_no_snapshot() {
        let files: RewindFiles =
            serde_json::from_str(r#"{"state":"unavailable","reason":"somethingNew"}"#).unwrap();
        assert_eq!(
            files,
            RewindFiles::Unavailable {
                reason: FilesReason::NoSnapshot
            }
        );
    }

    #[test]
    fn a_mark_can_be_undone_until_something_follows() {
        let mark: RewindMark =
            serde_json::from_str(r#"{"id":"r","after":"m1","removed":2}"#).unwrap();
        assert!(mark.undoable(Some("m1")));
        assert!(!mark.undoable(Some("m2")));
        assert!(!mark.undoable(None));
        let start: RewindMark = serde_json::from_str(r#"{"id":"r","removed":1}"#).unwrap();
        assert!(start.undoable(None));
    }
}
