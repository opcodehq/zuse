//! Canonical session command payloads shared by transport, engine and clients.
use crate::{RunRequest, UserInputAnswer};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionCommandKind {
    Run,
    Steer,
    Interrupt,
    RespondInput,
    StopBackgroundTask,
    ChatCommand,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SessionCommandPayload {
    #[serde(rename_all = "camelCase")]
    Run {
        request: RunRequest,
        /// Client-minted message id for the optimistic user entry (dedup key).
        message_id: String,
    },
    #[serde(rename_all = "camelCase")]
    Steer {
        prompt: String,
        message_id: Option<String>,
    },
    Interrupt {},
    #[serde(rename_all = "camelCase")]
    RespondInput {
        request_id: String,
        answers: Vec<UserInputAnswer>,
    },
    /// Stop one background task of the chat's runtime (a shell, a dev
    /// server) without ending the turn. Hosts that predate it skip it.
    #[serde(rename_all = "camelCase")]
    StopBackgroundTask {
        task_id: String,
    },
    /// A slash command Zuse answers itself (`/mcp`): the host writes `text`
    /// as the user's message and a card as the reply, without involving the
    /// agent. Hosts that don't know `name` reject it; hosts older than
    /// `capabilities::CHAT_COMMANDS_V1` can't read the entry at all, so
    /// clients check that capability first.
    #[serde(rename_all = "camelCase")]
    ChatCommand {
        name: String,
        message_id: String,
        text: String,
    },
}

impl SessionCommandPayload {
    pub fn kind(&self) -> SessionCommandKind {
        match self {
            SessionCommandPayload::Run { .. } => SessionCommandKind::Run,
            SessionCommandPayload::Steer { .. } => SessionCommandKind::Steer,
            SessionCommandPayload::Interrupt {} => SessionCommandKind::Interrupt,
            SessionCommandPayload::RespondInput { .. } => SessionCommandKind::RespondInput,
            SessionCommandPayload::StopBackgroundTask { .. } => {
                SessionCommandKind::StopBackgroundTask
            }
            SessionCommandPayload::ChatCommand { .. } => SessionCommandKind::ChatCommand,
        }
    }
}

/// `QueueCommand`: a durable command into the chat doc, which the host
/// device drains.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueCommandParams {
    pub chat_id: String,
    pub command: SessionCommandPayload,
    /// Queued attachments (bytes already committed locally as `pending://`
    /// refs) the engine delivers to a remote host AFTER the command is
    /// durably queued — never as a gate in front of it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub transfers: Vec<AttachmentTransfer>,
    /// Sent by agent tooling (the Zuse MCP server), not a person: it never
    /// reopens a snoozed or settled thread.
    #[serde(default)]
    pub automated: bool,
}

/// One queued attachment a `QueueCommand` asks the engine to deliver: the
/// bytes are already committed to THIS device's uploads dir under
/// `{id8}-{sanitize(file_name)}`; the transfer pushes them to the chat's
/// host device by upload identity (never by arbitrary path).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentTransfer {
    pub upload_id: String,
    pub file_name: String,
}

/// `QueueCommand` → `{commandId}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuedCommand {
    pub command_id: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandBasedOn {
    pub turn_id: Option<String>,
    pub frontier: Option<String>,
}
