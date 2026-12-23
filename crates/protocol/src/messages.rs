//! The message contract: how every app sends a message, acts on one and reads
//! what became of it, wherever its conversation runs
//! (`.context/foundation/SIMPLE-PLAN.md` section 2). All JSON is camelCase.
//!
//! ```text
//! POST /v1/cloud/workspaces/{ws}/conversations/{session}/messages            Submit -> Receipt
//! POST /v1/cloud/workspaces/{ws}/conversations/{session}/messages/{id}/act   Act    -> Receipt
//! GET  /v1/cloud/workspaces/{ws}/conversations/{session}/messages?since=&ids=&limit=  -> Records
//! ```
//!
//! What to rely on:
//! - `messageId` is minted by the sender once, before the first attempt, and
//!   is the message's only identity. Sending it again is the same message:
//!   the answer is the stored [`Receipt`], whatever the bytes of the repeat.
//! - **An answer** is `200` with a [`Receipt`], or a reply whose body parses
//!   as a [`Refusal`] ([`answer_of`]). A refusal is final. Anything else (a
//!   timeout, a 5xx, a 404 without that body, garbage) is no answer: send the
//!   same bytes again.
//! - After its receipt the message is the server's. A sender shows it from
//!   [`Records`] and never turns it back into a draft, except after a receipt
//!   with `state=cancelled` or a refusal.
//! - A sender never sends message n+1 of a conversation before n has a
//!   receipt or a refusal.
//! - Every string set here can grow. Show an unknown held reason as waiting,
//!   an unknown state as sent, an unknown refusal with its own code.
use crate::cloud_assets::Asset;
use crate::cloud_task_commands::{Input, RunSelection};
use serde::{Deserialize, Serialize};

/// `POST` a [`Submit`]; `GET` answers [`Records`].
pub fn messages_path<'a>(workspace: &'a str, session: &'a str) -> [&'a str; 7] {
    [
        "v1",
        "cloud",
        "workspaces",
        workspace,
        "conversations",
        session,
        "messages",
    ]
}
/// `POST` an [`Act`] on one message.
pub fn act_path<'a>(workspace: &'a str, session: &'a str, message: &'a str) -> [&'a str; 9] {
    [
        "v1",
        "cloud",
        "workspaces",
        workspace,
        "conversations",
        session,
        "messages",
        message,
        "act",
    ]
}
/// Most records one read answers.
pub const MAX_READ: usize = 200;
/// Finished records a read without `since` answers, besides every unfinished
/// one.
pub const RECENT_FINISHED: usize = 64;

// ---------------------------------------------------------------- submit

/// What the person asked for. The server and the computer decide when.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Intent {
    #[default]
    Run,
    /// After the running turn.
    Queue,
    /// Into the running turn; a turn of its own when that is not possible.
    JoinTurn,
}
/// What a message says. Files are already uploaded: references, never bytes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Content {
    pub text: String,
    /// Files the server holds until the message is terminal.
    #[serde(default)]
    pub attachments: Vec<Asset>,
    /// Files uploaded straight to the computer: their absolute paths there.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub computer_files: Vec<String>,
    #[serde(default)]
    pub file_refs: Vec<String>,
    #[serde(default)]
    pub skill_refs: Vec<String>,
    #[serde(default)]
    pub annotations: Vec<String>,
    #[serde(default)]
    pub as_goal: bool,
}
impl Content {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }
    /// The stored form: the content with the settings it was sent with.
    pub fn into_input(self, settings: Option<RunSelection>) -> Input {
        Input {
            run_selection: settings,
            text: self.text,
            attachments: self.attachments,
            computer_files: self.computer_files,
            file_refs: self.file_refs,
            skill_refs: self.skill_refs,
            annotations: self.annotations,
            as_goal: self.as_goal,
            source: None,
        }
    }
    /// What a record's stored input said, without its settings.
    pub fn of(input: &Input) -> Self {
        Self {
            text: input.text.clone(),
            attachments: input.attachments.clone(),
            computer_files: input.computer_files.clone(),
            file_refs: input.file_refs.clone(),
            skill_refs: input.skill_refs.clone(),
            annotations: input.annotations.clone(),
            as_goal: input.as_goal,
        }
    }
}
/// A message, sent once and then again as the same bytes until it has an
/// answer. Its conversation is in the path.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Submit {
    pub message_id: String,
    pub content: Content,
    /// What the composer showed. The message keeps them, and they become the
    /// conversation's. Without them it runs on the conversation's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<RunSelection>,
    #[serde(default)]
    pub intent: Intent,
}

// ---------------------------------------------------------------- act

/// What a person can do with a message. Every verb can be sent again: one
/// that already took effect, or that no longer applies because the message
/// moved on, answers the message's [`Receipt`] as it is now.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "verb", rename_all = "kebab-case")]
pub enum Verb {
    /// Always answered with a receipt. Not started yet: `cancelled`, and the
    /// id never runs. An id the server has not seen is remembered as
    /// cancelled, so a late copy of its submit answers `cancelled` too.
    /// Started: the receipt says so and the record stands (stopping a
    /// running turn is a control, not this).
    Cancel,
    /// Failed or interrupted: run it again under the same id, as its next
    /// attempt.
    Retry,
    /// Failed or interrupted: stop showing it. Its files are released.
    Dismiss,
    /// Waiting: replace what it says. Needs [`Act::revision`].
    Edit { content: Box<Content> },
    /// Waiting: to this place among the waiting. Needs [`Act::revision`].
    #[serde(rename_all = "camelCase")]
    Move { to_index: usize },
    /// Waiting: before everything else, stopping the running turn.
    SendNow,
    /// Waiting: into the running turn.
    JoinTurn,
}
/// One act on the message named in the path.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Act {
    #[serde(flatten)]
    pub verb: Verb,
    /// The record's `revision` the person saw. Required for `edit` and
    /// `move`, which refuse with `message-changed` when the record changed
    /// since (an edit to the content it already has answers its receipt).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<i64>,
}

// ---------------------------------------------------------------- answers

/// What the server says about a message it was just given, and again for
/// every repeat. Without its text: the sender has it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Receipt {
    pub message_id: String,
    pub state: MessageState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_reason: Option<String>,
    pub attempt: u32,
    /// Where the computer's records stood when this was written: read
    /// [`Records`] `since` any earlier revision to see the message.
    pub revision: i64,
    /// A short name for this message in logs and support: the first 8
    /// characters of the Crockford base32 of the SHA-256 of `messageId`. A
    /// sender can derive it too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
}
/// Why a message or act was not taken. There is no record of a refused
/// message; the sender keeps the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RefusalReason {
    /// Malformed, too large, or the queue is full.
    Invalid,
    NotAllowed,
    /// Archived, moved away, or not a conversation of this computer.
    ConversationUnavailable,
    ModelNotOffered,
    /// The agent this model runs on is not connected.
    AgentNotConnected,
    FileMissing,
    PlanOrCreditsNeeded,
    /// Acts only: the message changed since the revision the act names, or
    /// the server has no such message. The next read says what it is now.
    MessageChanged,
    #[serde(other)]
    Other,
}
/// The body of every refusal, whatever its 4xx status.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Refusal {
    pub reason: RefusalReason,
    /// The server's own code, for the log and the copied error text.
    pub code: String,
    /// As [`Receipt::reference`], when the refusal is about one message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
}
/// What a reply to a [`Submit`] or an [`Act`] is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    Receipt(Receipt),
    /// Final: nothing was taken.
    Refused(Refusal),
    /// Not an answer: send the same bytes again.
    None,
}
/// The one reading of a reply, for every sender: `status` is the HTTP status
/// (0 when there was none) and `body` what came with it.
pub fn answer_of(status: u16, body: &[u8]) -> Answer {
    if status == 200 {
        return serde_json::from_slice(body).map_or(Answer::None, Answer::Receipt);
    }
    if !(400..500).contains(&status) {
        return Answer::None;
    }
    serde_json::from_slice(body).map_or(Answer::None, Answer::Refused)
}

// ---------------------------------------------------------------- records

/// Where one message is. Text a reader does not know reads as `Other`, shown
/// as sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MessageState {
    /// The server has it and will send it.
    Accepted,
    /// The server has it and it waits; `heldReason` says for what.
    Held,
    /// The computer has it and has not started.
    Delivered,
    Started,
    Finished,
    Failed,
    /// Removed or stopped before it did anything, or stopped by a person.
    Cancelled,
    /// The computer lost it part way; it may have done some of its work.
    Interrupted,
    #[serde(other)]
    Other,
}
/// One message a person, chat app or thread sent, from the moment the server
/// accepted it. The server is its only writer.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageRecord {
    pub message_id: String,
    pub session_id: String,
    pub state: MessageState,
    /// One of [`held`], or one this reader does not know.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_reason: Option<String>,
    /// Why it failed or was interrupted: a
    /// [`crate::failure_class::FailureClass`], never the provider's text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome_code: Option<String>,
    #[serde(default)]
    pub waiting_for_person: bool,
    /// 1, and one more each time it was tried again.
    pub attempt: u32,
    /// Why the attempt before this one ended. Set while the message continues
    /// after an interruption, by itself or because a person pressed Retry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_cause: Option<String>,
    /// It ended failed or interrupted, and nobody has retried or dismissed it:
    /// show why. An automatic retry that is due keeps it false.
    #[serde(default)]
    pub notice_open: bool,
    /// The server takes [`Verb::Retry`] for it now.
    #[serde(default)]
    pub can_retry: bool,
    /// The computer's record revision at this record's last change.
    pub revision: i64,
    /// Set only while it can be moved, edited, sent now or removed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<i64>,
    /// Its id in the queue commands. Equal to `messageId` except for messages
    /// older apps queued.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    pub accepted_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivered_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<i64>,
    pub input: Input,
}

/// Why an accepted message waits. None of these is ever a refusal.
pub mod held {
    pub const COMPUTER_ASLEEP: &str = "computer-asleep";
    pub const COMPUTER_WAKING: &str = "computer-waking";
    pub const COMPUTER_UPDATING: &str = "computer-updating";
    pub const AGENT_UPDATING: &str = "agent-updating";
    pub const COMPUTER_RESTARTING: &str = "computer-restarting";
    pub const COMPUTER_RECREATING: &str = "computer-recreating";
    /// A new Intern's computer has not opened this conversation yet.
    pub const COMPUTER_STARTING: &str = "computer-starting";
    /// Setup or repair failed: the computer has its own Retry.
    pub const COMPUTER_NEEDS_ATTENTION: &str = "computer-needs-attention";
    pub const TURN_RUNNING: &str = "turn-running";
    pub const EARLIER_MESSAGE: &str = "earlier-message";
    pub const PAUSED_BY_PERSON: &str = "paused-by-person";
    pub const BEING_EDITED: &str = "being-edited";
    pub const MOVING: &str = "moving-to-another-computer";
    /// Ran out after it was sent; at the moment of sending it is a refusal.
    pub const PLAN_OR_CREDITS_NEEDED: &str = "plan-or-credits-needed";
    /// Changed after it was sent; at the moment of sending it is a refusal.
    pub const SENDER_ACCESS_CHANGED: &str = "sender-access-changed";
    pub const ALL: [&str; 15] = [
        COMPUTER_ASLEEP,
        COMPUTER_WAKING,
        COMPUTER_UPDATING,
        AGENT_UPDATING,
        COMPUTER_RESTARTING,
        COMPUTER_RECREATING,
        COMPUTER_STARTING,
        COMPUTER_NEEDS_ATTENTION,
        TURN_RUNNING,
        EARLIER_MESSAGE,
        PAUSED_BY_PERSON,
        BEING_EDITED,
        MOVING,
        PLAN_OR_CREDITS_NEEDED,
        SENDER_ACCESS_CHANGED,
    ];
}

// ---------------------------------------------------------------- read

/// The query of a records read.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadQuery {
    /// Only records changed after this revision, oldest change first.
    /// Without it: every unfinished record and the newest
    /// [`RECENT_FINISHED`] finished ones, in the order they were accepted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<i64>,
    /// Only these message ids, comma separated; any age.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ids: Option<String>,
    /// At most [`MAX_READ`], which is also the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}
/// One read of a conversation's records.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Records {
    pub records: Vec<MessageRecord>,
    /// Every change up to this revision is in a read that asked `since` an
    /// earlier one. One number per computer, shared with [`SettingsView`].
    pub revision: i64,
    /// More changed than fits: read again `since` this `revision`.
    #[serde(default)]
    pub more: bool,
    pub settings: SettingsView,
}

// ---------------------------------------------------------------- settings

/// What a conversation runs with, shared by everyone in it. They change only
/// when a message that carries settings is accepted; a pick in a composer is
/// that composer's until it sends. A message keeps the settings it was sent
/// with.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsView {
    pub session_id: String,
    /// `None` until something is picked or sent in a conversation that was
    /// opened empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<RunSelection>,
    /// Grows with every change, in the computer's one order. A view with a
    /// lower revision than the one shown is stale.
    pub revision: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_by: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed_at: Option<i64>,
    /// Settings this conversation does not let anyone change: `access` for
    /// an Intern.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fixed: Vec<String>,
}
// ------------------------------------------------- leaving with the old code
// Not part of the contract. Everything below goes in this branch together
// with the server and computer code that still names it.

pub const MESSAGE_RECORD_VERSION: u32 = 1;
pub const CONVERSATION_SETTINGS_VERSION: u32 = 1;
pub fn settings_path<'a>(workspace: &'a str, session: &'a str) -> [&'a str; 7] {
    [
        "v1",
        "cloud",
        "workspaces",
        workspace,
        "conversations",
        session,
        "settings",
    ]
}
/// An agent and model with everything that belongs to it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelPick {
    pub harness: crate::HarnessId,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<crate::ReasoningLevel>,
    #[serde(default)]
    pub model_options: serde_json::Map<String, serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payer: Option<crate::cloud_launch::Payer>,
}
/// A pick. It names only what changed, so two people changing different things
/// do not undo each other, and sending it again changes nothing. It never
/// wakes a computer and never touches a running turn.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsPick {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelPick>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<crate::SandboxLevel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<bool>,
}
impl SettingsPick {
    /// What a change of a chat's own settings picked. Settings that only mean
    /// something on that device are the server's to drop.
    pub fn between(before: &crate::ChatConfig, after: &crate::ChatConfig) -> Self {
        let model = (before.harness != after.harness
            || before.model != after.model
            || before.reasoning != after.reasoning
            || before.model_options != after.model_options)
            .then(|| after.model.clone())
            .flatten()
            .map(|model| ModelPick {
                harness: after.harness,
                model,
                reasoning: after.reasoning,
                model_options: after.model_options.clone(),
                payer: None,
            });
        Self {
            model,
            access: (before.sandbox != after.sandbox).then_some(after.sandbox),
            plan: (before.plan != after.plan).then_some(after.plan),
        }
    }
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}
/// A pick made on the computer itself (an app from before
/// [`settings_path`]), which it sends on: the server keeps the settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputerPick {
    pub session_id: String,
    pub pick: SettingsPick,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_changed_chat_config_is_a_pick_of_what_changed() {
        let before: crate::ChatConfig = serde_json::from_value(
            serde_json::json!({"harness":"codex","model":"a","reasoning":null,"sandbox":"auto"}),
        )
        .unwrap();
        assert!(SettingsPick::between(&before, &before).is_empty());
        let mut after = before.clone();
        after.plan = true;
        assert_eq!(
            serde_json::json!(SettingsPick::between(&before, &after)),
            serde_json::json!({"plan":true})
        );
        after.model = Some("b".into());
        let pick = SettingsPick::between(&before, &after);
        assert_eq!(pick.model.unwrap().model, "b");
        assert_eq!(pick.access, None);
    }
}
