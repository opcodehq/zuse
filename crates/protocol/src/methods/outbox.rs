//! The desktop engine's outbox: what an app says to send a message to a
//! cloud conversation and to learn what became of it.
//!
//! ```text
//! OutboxSend ─▶ row saved (text, settings, copies of the files)
//!                 ─▶ files uploaded ─▶ request frozen ─▶ the same bytes until an answer
//!                      ├─ receipt ───────────▶ row gone; the server's record shows it
//!                      ├─ receipt cancelled ─▶ row `cancelled` ┐ kept until a composer saved
//!                      └─ refusal ───────────▶ row `refused`   ┘ the draft: OutboxAck
//! OutboxWatch ─▶ {sending, records, settings, refusal}, now and on every change
//! OutboxPrepare ─▶ a file attached to a draft starts uploading now; a send
//!                  that names its `uploadId` takes the upload along
//! ```
//!
//! Only the server's contract ([`crate::messages`]) crosses the network; these
//! shapes stay between an app and its own engine.
use crate::messages::{MessageRecord, Paused, Refusal, SettingsView, Submit};
use serde::{Deserialize, Serialize};

/// A cloud conversation, and the account it is sent as.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Conversation {
    pub account_id: String,
    #[serde(default)]
    pub organization_id: Option<String>,
    pub workspace_id: String,
    pub session_id: String,
}

/// A file on this device that goes with a message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalFile {
    pub name: String,
    pub mime_type: String,
    /// Where it is on this device. In a [`Send`]: anywhere, and the engine
    /// copies it. In a [`Row`]: the engine's copy, there until the row goes.
    pub path: String,
    /// The upload [`Prepare`] started for it, if one did: the same bytes
    /// under the same name, so the engine uses what is already up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upload_id: Option<String>,
}

/// `OutboxSend`. The same `submit.messageId` again is the same message: its
/// row is answered and nothing else happens.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Send {
    pub conversation: Conversation,
    /// Without the files below: the engine adds them once they are uploaded.
    pub submit: Submit,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<LocalFile>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum RowState {
    /// On its way, for as long as it takes. Never a draft.
    Sending,
    /// Final: the server did not take it. A draft once acknowledged.
    Refused { refusal: Refusal },
    /// The person cancelled it and the server confirmed that it never ran. A
    /// draft once acknowledged.
    Cancelled,
}
/// A message this device still holds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub conversation: Conversation,
    pub submit: Submit,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<LocalFile>,
    pub created_at: i64,
    /// The person asked to cancel it; the server has not answered yet.
    #[serde(default)]
    pub cancelling: bool,
    /// The bytes of its files that are uploaded, of all of them. Both zero
    /// without files.
    #[serde(default)]
    pub uploaded: u64,
    #[serde(default)]
    pub upload_total: u64,
    /// Why nothing is sent right now, when the reason is on this device
    /// ([`ANOTHER_ACCOUNT_OPEN`]). It is sent as soon as that ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_for: Option<String>,
    #[serde(flatten)]
    pub state: RowState,
}
/// [`Row::waiting_for`]: the app is signed in to another account or
/// organization than the one the message is sent as.
pub const ANOTHER_ACCOUNT_OPEN: &str = "another-account-open";

/// `OutboxPrepare`: upload `file` for `conversation`'s computer now, ahead
/// of the message it will go with. A stream of [`Prepared`] that stays open:
/// closing it before a send named `upload_id` stops the upload. Never
/// needed: a file that was not prepared, or whose upload failed, is uploaded
/// when its message is sent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Prepare {
    pub conversation: Conversation,
    pub upload_id: String,
    pub file: LocalFile,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Prepared {
    pub sent: u64,
    pub total: u64,
    /// It ended: uploaded, or left for the send.
    pub done: bool,
}

/// `OutboxWatch`: a stream of [`Watched`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Watch {
    pub conversation: Conversation,
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Watched {
    /// This device's rows of the conversation, oldest first.
    pub sending: Vec<Row>,
    /// The server's records: every unfinished one and the newest finished
    /// ones, in the order they were accepted. Empty until the first read.
    pub records: Vec<MessageRecord>,
    /// `None` until the first read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<SettingsView>,
    /// The newest read's [`crate::messages::Records::paused`]: the
    /// conversation's queue is paused, also when nothing waits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused: Option<Paused>,
    /// The server refused the newest read, for good: the conversation is not
    /// there for this account. What was read before stays in `records`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<Refusal>,
}

/// `OutboxAck`: the text and files of a refused or cancelled row are saved in
/// a draft, so the row and its files can go. Anything else is left alone.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ack {
    pub conversation: Conversation,
    pub message_id: String,
}

/// The refusal codes of a row this device refused itself, for a file of it:
/// storage did not take it, it is over the size a message may carry, or its
/// copy on this device could not be read.
pub const FILE_REFUSED: &str = "outbox_file_refused";
pub const FILE_TOO_LARGE: &str = "outbox_file_too_large";
pub const FILE_UNREADABLE: &str = "outbox_file_unreadable";

/// What the person reads when a message could not be written on this device,
/// with `error` on a line of its own. Only a full disk asks for space.
pub fn unsaved(error: &(dyn std::error::Error + 'static)) -> String {
    use std::io::ErrorKind::{QuotaExceeded, StorageFull};
    let full = std::iter::successors(Some(error), |error| error.source()).any(|error| {
        let kind = error.downcast_ref::<std::io::Error>().map(|e| e.kind());
        matches!(kind, Some(StorageFull | QuotaExceeded))
            // The outbox's database says it in words.
            || error.to_string().contains("database or disk is full")
    });
    let next = if full {
        "Free up disk space, then send it again."
    } else {
        "Send it again."
    };
    format!("This message couldn't be saved on this device. {next}\n{error}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::{Content, Intent, RefusalReason};

    #[test]
    fn only_a_full_disk_asks_for_disk_space() {
        use std::io::{Error, ErrorKind};
        let full = unsaved(&Error::from(ErrorKind::StorageFull));
        assert!(full.contains("Free up disk space"), "{full}");
        let gone = unsaved(&Error::other("no such folder"));
        assert_eq!(
            gone,
            "This message couldn't be saved on this device. Send it again.\nno such folder"
        );
    }

    #[test]
    fn a_row_reads_back_with_its_state() {
        let row = Row {
            conversation: Conversation {
                account_id: "user_1".into(),
                organization_id: None,
                workspace_id: "ws-1".into(),
                session_id: "s1".into(),
            },
            submit: Submit {
                message_id: "m1".into(),
                content: Content::text("hello"),
                settings: None,
                intent: Intent::Queue,
            },
            files: vec![],
            created_at: 5,
            cancelling: false,
            uploaded: 0,
            upload_total: 0,
            waiting_for: None,
            state: RowState::Refused {
                refusal: Refusal {
                    reason: RefusalReason::ModelNotOffered,
                    code: "cloud_task_model_not_installed".into(),
                    reference: None,
                    missing: vec![],
                },
            },
        };
        let saved = serde_json::to_value(&row).unwrap();
        assert_eq!(saved["state"], "refused");
        assert_eq!(saved["refusal"]["reason"], "model-not-offered");
        assert_eq!(saved["submit"]["messageId"], "m1");
        assert_eq!(serde_json::from_value::<Row>(saved).unwrap(), row);
    }
}
