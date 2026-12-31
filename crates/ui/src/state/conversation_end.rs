//! Whether a conversation's owner is gone: its Intern was deleted, its cloud
//! computer was deleted, or its chat was archived. It is answered here once,
//! and every surface follows the answer: open tabs and the conversation in
//! front close, the sidebar, Interns and recents leave it out, and the
//! connection strip says so quietly instead of offering Reconnect.
//!
//! Three things learn that a conversation ended, and each writes it here:
//! deleting an Intern (this app's own command, or another app's, which the
//! Intern computer list shows as gone), and a cloud conversation reading its
//! computer's row or its controller's stop as deleted or archived. Only an
//! archived chat comes back: its mark lifts when it is opened again, or when
//! a list asked for after it ended names it active, wherever it was restored.
use super::cloud_sidebar::Read;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// Why a conversation ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ended {
    /// Its Intern was deleted, and the computers it ran on with it.
    InternDeleted,
    /// Its cloud computer was deleted (or is being deleted).
    Deleted,
    /// Its chat was archived; restoring it from Archived brings it back.
    Archived,
}

impl Ended {
    /// What a computer's row says, if it ended. A row read while deleting
    /// is already gone for this app.
    pub(crate) fn of_lifecycle(row: super::Lifecycle) -> Option<Self> {
        match row {
            super::Lifecycle::Deleted => Some(Self::Deleted),
            super::Lifecycle::Archived => Some(Self::Archived),
            _ => None,
        }
    }
    /// What the controller's connection status says, if it ended: its typed
    /// stop, or (from a controller older than the `deleted` reason) the
    /// archived refusal it used for both.
    pub(crate) fn of_status(status: &Value) -> Option<Self> {
        use zuse_engine::cloud::environment::{ARCHIVED_MESSAGE, DELETED_MESSAGE};
        match status["reason"].as_str() {
            Some("deleted") => return Some(Self::Deleted),
            Some("archived") => return Some(Self::Archived),
            Some(_) => return None,
            None => {}
        }
        match status["message"].as_str() {
            Some(DELETED_MESSAGE) => Some(Self::Deleted),
            Some(ARCHIVED_MESSAGE) => Some(Self::Archived),
            _ => None,
        }
    }
    /// An Intern's conversation says its Intern went, not its computer.
    pub(crate) fn for_intern(self, intern: bool) -> Self {
        match self {
            Self::Deleted if intern => Self::InternDeleted,
            other => other,
        }
    }
    /// The one quiet line a surface still showing it says. Never a retry:
    /// nothing a connection does brings it back.
    pub(crate) fn text(self) -> &'static str {
        match self {
            Self::InternDeleted => "This Intern was deleted.",
            Self::Deleted => "This computer was deleted.",
            Self::Archived => "This chat is archived. Restore it from Settings → Archived.",
        }
    }
}

/// The cloud computers whose conversations ended, and the Interns deleted,
/// as this app learned them. `revision` moves with every change so surfaces
/// reconcile only when something ended.
#[derive(Debug, Default)]
pub(crate) struct EndedConversations {
    /// Why each ended, and the newest list asked for by then: an answer to
    /// that one or an earlier one says nothing about a restore since.
    workspaces: HashMap<String, (Ended, Read)>,
    interns: HashSet<String>,
    revision: u64,
}

impl EndedConversations {
    /// `workspace`'s conversations ended. A final end is never replaced by
    /// a weaker one (a deleted computer read again as archived stays
    /// deleted). Returns whether anything changed.
    pub(super) fn end_workspace(&mut self, workspace: &str, why: Ended, read: Read) -> bool {
        if workspace.is_empty() {
            return false;
        }
        let rank = |ended: Ended| match ended {
            Ended::Archived => 0,
            Ended::Deleted => 1,
            Ended::InternDeleted => 2,
        };
        match self.workspaces.get(workspace) {
            Some((known, _)) if rank(*known) >= rank(why) => false,
            _ => {
                self.workspaces.insert(workspace.to_owned(), (why, read));
                self.revision += 1;
                true
            }
        }
    }
    /// Intern `intern` was deleted.
    pub(crate) fn end_intern(&mut self, intern: &str) -> bool {
        let added = !intern.is_empty() && self.interns.insert(intern.to_owned());
        if added {
            self.revision += 1;
        }
        added
    }
    /// The user reopens an archived chat (restored, or opened from its live
    /// row): its mark lifts. Deletion is final and stays.
    pub(crate) fn reopen(&mut self, workspace: &str) -> bool {
        if self.workspace(workspace) == Some(Ended::Archived) {
            self.workspaces.remove(workspace);
            self.revision += 1;
            return true;
        }
        false
    }
    /// The account's list asked for at `read` names `workspace` active. An
    /// archived chat was restored if the list was asked for after it ended.
    pub(super) fn listed_active(&mut self, workspace: &str, read: Read) -> bool {
        match self.workspaces.get(workspace) {
            Some((Ended::Archived, ended)) if read > *ended => self.reopen(workspace),
            _ => false,
        }
    }
    pub(crate) fn workspace(&self, workspace: &str) -> Option<Ended> {
        self.workspaces.get(workspace).map(|(why, _)| *why)
    }
    pub(crate) fn intern_deleted(&self, intern: &str) -> bool {
        self.interns.contains(intern)
    }
    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }
    /// Another account or organization: nothing learned under the old one
    /// applies.
    pub(crate) fn clear(&mut self) {
        if !self.workspaces.is_empty() || !self.interns.is_empty() {
            self.workspaces.clear();
            self.interns.clear();
            self.revision += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The controller's stop for a deleted computer, and the archived
    /// refusal an older controller sent for both, end the conversation; any
    /// other stop (asleep, signed out, a failed setup) does not.
    #[test]
    fn a_deleted_or_archived_stop_ends_the_conversation() {
        use zuse_engine::cloud::environment::{ARCHIVED_MESSAGE, DELETED_MESSAGE};
        assert_eq!(
            Ended::of_status(
                &json!({"state":"blocked","reason":"deleted","message":DELETED_MESSAGE})
            ),
            Some(Ended::Deleted)
        );
        assert_eq!(
            Ended::of_status(
                &json!({"state":"blocked","reason":"archived","message":ARCHIVED_MESSAGE})
            ),
            Some(Ended::Archived)
        );
        assert_eq!(
            Ended::of_status(&json!({"state":"blocked","message":ARCHIVED_MESSAGE})),
            Some(Ended::Archived)
        );
        for other in [
            json!({"state":"paused","reason":"asleep","message":"Cloud workspace is paused."}),
            json!({"state":"blocked","reason":"signedOut","message":ARCHIVED_MESSAGE}),
            json!({"state":"failed","reason":"setupFailed","message":"Repository syncing failed."}),
            json!({"state":"reconnecting","fault":"cloud"}),
            json!({"state":"ready","epoch":2}),
        ] {
            assert_eq!(Ended::of_status(&other), None, "{other}");
        }
        assert_eq!(
            Ended::of_lifecycle(super::super::Lifecycle::of_row(
                &json!({"state":"deleting"})
            )),
            Some(Ended::Deleted)
        );
        assert_eq!(
            Ended::of_lifecycle(super::super::Lifecycle::of_row(
                &json!({"state":"ready","desiredState":"archived"})
            )),
            Some(Ended::Archived)
        );
        assert_eq!(
            Ended::of_lifecycle(super::super::Lifecycle::of_row(&json!({"state":"paused"}))),
            None
        );
        for ended in [Ended::InternDeleted, Ended::Deleted, Ended::Archived] {
            assert!(!ended.text().contains("Unarchive"), "{ended:?}");
            assert!(!ended.text().contains("Reconnect"), "{ended:?}");
        }
    }

    #[test]
    fn deletion_is_final_and_only_archiving_lifts() {
        let mut ended = EndedConversations::default();
        let read = Read::default();
        assert!(ended.end_workspace("computer", Ended::Archived, read));
        assert!(ended.reopen("computer"), "a restored chat comes back");
        assert_eq!(ended.workspace("computer"), None);
        assert!(ended.end_workspace("computer", Ended::InternDeleted, read));
        let revision = ended.revision();
        assert!(!ended.end_workspace("computer", Ended::Archived, read));
        assert!(!ended.end_workspace("computer", Ended::Deleted, read));
        assert!(!ended.reopen("computer"), "deletion is final");
        assert_eq!(ended.workspace("computer"), Some(Ended::InternDeleted));
        assert_eq!(ended.revision(), revision);
        assert!(ended.end_intern("seo"));
        assert!(!ended.end_intern("seo"));
        assert!(ended.intern_deleted("seo"));
        ended.clear();
        assert_eq!(ended.workspace("computer"), None);
        assert!(!ended.intern_deleted("seo"));
    }
}
