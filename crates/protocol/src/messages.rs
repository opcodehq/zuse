//! The message contract: what an app needs to send a message, act on one and
//! show it, wherever its conversation runs
//! (internal-docs/foundation/one-message-pipeline.md).
//!
//! ```text
//! app ── Submission ─▶ engine ── message_request ─▶ server ─▶ SendReply
//! app ── Verb ───────▶ engine ── act_request ─────▶ server ─▶ SendReply
//! app ◀─ [Message] ── engine ◀─ history `messages` ─ server
//! ```
//!
//! What to rely on:
//! - `message_id` is minted by the app once, before the first attempt, and is
//!   the message's only identity. Sending it again is the same message.
//! - An HTTP error with a code is a [`Refusal`] and final. No answer is not:
//!   send the same request again.
//! - Use [`Action::Retry`], [`Action::Dismiss`] and `joinTurn` only with a
//!   server whose history carries `messageRecordVersion` of at least
//!   [`MESSAGE_RECORD_VERSION`]. Settings need `conversationSettingsVersion`
//!   of at least [`CONVERSATION_SETTINGS_VERSION`]. A server may stop sending
//!   either at any time (a part turned off, a rollback): read them each time.
//! - Every string set here can grow. Show an unknown held reason as waiting,
//!   an unknown state as sent, an unknown refusal with its own code.
use crate::cloud_task_commands::{Action, Input, Request, RunSelection, WakePolicy};
use serde::{Deserialize, Serialize};

/// `messageRecordVersion` in a history read that carries
/// [`MessageRecord`]s as `messages`. A computer's own metadata carries it too,
/// where it says that the server takes this module's requests: an app can ask
/// before it sends, and before there is any history. Only the history read
/// loses it when the server stops sending `messages`.
pub const MESSAGE_RECORD_VERSION: u32 = 1;
/// `conversationSettingsVersion` in a history read that carries a
/// [`SettingsView`] as `conversationSettings`.
pub const CONVERSATION_SETTINGS_VERSION: u32 = 1;
/// `GET` answers a [`SettingsView`]; `POST` takes a [`SettingsPick`] and
/// answers the view after it.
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
    /// The server takes [`Action::Retry`] for it now.
    #[serde(default)]
    pub can_retry: bool,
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

// ---------------------------------------------------------------- refusals

/// Why a message or act was not taken. There is no record of a refused
/// message; the app keeps the text.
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
    /// This id already names a different message.
    SameIdDifferentContent,
    PlanOrCreditsNeeded,
    /// An act on a message that was sent, removed or changed meanwhile. The
    /// next read says what it is now.
    MessageChanged,
    #[serde(other)]
    Other,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Refusal {
    pub reason: RefusalReason,
    /// The server's own code, for the log and the copied error text.
    pub code: String,
}
impl Refusal {
    pub fn from_code(code: &str) -> Self {
        Self {
            reason: REFUSALS
                .iter()
                .find(|(known, _)| *known == code)
                .map_or(RefusalReason::Other, |(_, reason)| *reason),
            code: code.to_owned(),
        }
    }
}
/// The codes of today's server. A code that is missing is still a refusal.
pub const REFUSALS: &[(&str, RefusalReason)] = {
    use RefusalReason::*;
    &[
        ("cloud_task_input_invalid", Invalid),
        ("cloud_task_input_too_large", Invalid),
        ("cloud_task_command_too_large", Invalid),
        ("cloud_task_command_identity_invalid", Invalid),
        ("cloud_task_message_invalid", Invalid),
        ("cloud_task_assets_too_large", Invalid),
        ("cloud_task_queue_identity_invalid", Invalid),
        ("cloud_task_queue_full", Invalid),
        ("cloud_task_message_source_not_allowed", NotAllowed),
        ("workspace_sharing_changed", NotAllowed),
        ("agent_connection_personal_only", NotAllowed),
        ("cloud_task_settings_fixed", NotAllowed),
        ("cloud_task_session_not_registered", ConversationUnavailable),
        ("cloud_workspace_unavailable", ConversationUnavailable),
        (crate::cloud_handoff::IN_PROGRESS, ConversationUnavailable),
        (crate::cloud_handoff::CHAT_MOVED, ConversationUnavailable),
        ("cloud_task_model_not_installed", ModelNotOffered),
        ("cloud_task_model_required", ModelNotOffered),
        ("cloud_task_model_reasoning_invalid", ModelNotOffered),
        ("cloud_task_model_option_invalid", ModelNotOffered),
        ("cloud_task_agent_required", ModelNotOffered),
        ("cloud_task_agent_not_installed", ModelNotOffered),
        ("workspace_agent_switch_update_required", ModelNotOffered),
        ("agent_connection_required", AgentNotConnected),
        (
            "workspace_model_connection_required_for_shared_edit",
            AgentNotConnected,
        ),
        ("cloud_task_queue_identity_conflict", SameIdDifferentContent),
        (
            "cloud_task_command_idempotency_conflict",
            SameIdDifferentContent,
        ),
        ("workspace_plan_required", PlanOrCreditsNeeded),
        ("cloud_entitlement_required", PlanOrCreditsNeeded),
        ("cloud_billing_hold", PlanOrCreditsNeeded),
        ("cloud_billing_period_missing", PlanOrCreditsNeeded),
        ("cloud_usage_hold", PlanOrCreditsNeeded),
        ("cloud_usage_plan_required", PlanOrCreditsNeeded),
        ("cloud_member_limit_reached", PlanOrCreditsNeeded),
        ("workspace_machine_limit_reached", PlanOrCreditsNeeded),
        ("workspace_agreement_expired", PlanOrCreditsNeeded),
        ("cloud_task_queue_not_found", MessageChanged),
        ("cloud_task_queue_already_claimed", MessageChanged),
        ("cloud_task_queue_changed", MessageChanged),
        ("cloud_task_queue_edit_locked", MessageChanged),
        ("cloud_task_message_not_retryable", MessageChanged),
    ]
};

// ---------------------------------------------------------------- send, act

/// Where a conversation runs.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "on", rename_all = "kebab-case")]
pub enum ConversationRef {
    /// This device.
    #[serde(rename_all = "camelCase")]
    Local { chat_id: String },
    /// Another of the person's devices.
    #[serde(rename_all = "camelCase")]
    Device { device_id: String, chat_id: String },
    #[serde(rename_all = "camelCase")]
    Cloud {
        workspace_id: String,
        session_id: String,
    },
}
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
/// A message as an app hands it over, once. Files are already uploaded:
/// references, never bytes.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Submission {
    pub message_id: String,
    pub conversation: ConversationRef,
    /// `runSelection` is what the composer showed. Without it the message
    /// runs on the conversation's settings.
    pub input: Input,
    #[serde(default)]
    pub intent: Intent,
}
/// What a person can do with a message that exists.
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "verb", rename_all = "kebab-case")]
pub enum Verb {
    /// Failed or interrupted: try it again under the same id.
    Retry,
    /// Failed or interrupted: stop showing it.
    Dismiss,
    /// Waiting: remove it. (Stopping a running turn is a control, not this.)
    Remove,
    Edit {
        input: Box<Input>,
    },
    #[serde(rename_all = "camelCase")]
    Move {
        to_index: usize,
    },
    /// Waiting: before everything else, stopping the running turn.
    SendNow,
    /// Waiting: into the running turn.
    JoinTurn,
}
/// What the server says about a message it was just given. Without its text:
/// the app has it, and this is kept as a receipt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageReceipt {
    pub message_id: String,
    pub state: MessageState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_reason: Option<String>,
    pub attempt: u32,
    pub revision: i64,
}
/// The part of a task command's answer an app of this contract reads. Without
/// `message` the server is older: read `commandAdmissions` instead.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendReply {
    pub command_id: String,
    pub durably_admitted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<MessageReceipt>,
}
/// A message as an app shows it: the server's record, or one only this device
/// has so far.
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "from", rename_all = "kebab-case")]
pub enum Message {
    Record {
        record: Box<MessageRecord>,
    },
    /// Being sent, for as long as no answer came.
    Sending {
        submission: Box<Submission>,
    },
    /// Refused, or no answer within the budget. Retry sends the same id.
    NotSent {
        submission: Box<Submission>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        refusal: Option<Refusal>,
    },
}

/// The one request a message is sent as, by every app.
pub fn message_request(session: &str, message: &str, input: Input, intent: Intent) -> Request {
    Request {
        command_id: message.to_owned(),
        session_id: session.to_owned(),
        wake: WakePolicy::ExplicitResume,
        action: Action::Queue {
            queue_id: message.to_owned(),
            message_id: message.to_owned(),
            input,
            hold_for_turn_end: intent == Intent::Queue,
            join_turn: intent == Intent::JoinTurn,
        },
    }
}
/// The one request an act on `record` is sent as. `command` is minted once per
/// click and kept while the request is sent again.
pub fn act_request(command: &str, record: &MessageRecord, verb: Verb) -> Request {
    let queue_id = record
        .queue_id
        .clone()
        .unwrap_or_else(|| record.message_id.clone());
    let revision = record.revision;
    let message_id = record.message_id.clone();
    let wakes = matches!(verb, Verb::Retry | Verb::SendNow);
    let action = match verb {
        Verb::Retry => Action::Retry { message_id },
        Verb::Dismiss => Action::Dismiss { message_id },
        Verb::Remove => Action::Delete {
            queue_id,
            revision,
            lease_id: None,
        },
        Verb::Edit { input } => Action::Edit {
            queue_id,
            revision,
            input: *input,
            lease_id: None,
        },
        Verb::Move { to_index } => Action::Move {
            queue_id,
            revision,
            to_index,
        },
        Verb::SendNow => Action::SendNow { queue_id, revision },
        Verb::JoinTurn => Action::SteerNow {
            explicit: true,
            queue_id,
            revision,
            based_on: None,
        },
    };
    Request {
        command_id: command.to_owned(),
        session_id: record.session_id.clone(),
        wake: if wakes {
            WakePolicy::ExplicitResume
        } else {
            WakePolicy::PreserveSleep
        },
        action,
    }
}

// ---------------------------------------------------------------- settings

/// What a conversation runs with, shared by everyone in it. The latest pick or
/// send wins. A message keeps the settings it was sent with.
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
    /// Fields of [`SettingsPick`] this conversation does not let anyone
    /// change: `access` for an Intern.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fixed: Vec<String>,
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
