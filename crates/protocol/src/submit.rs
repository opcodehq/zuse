//! One way to hand a message to a conversation, wherever it runs.
//!
//! An app mints the message id once, hands a [`Submission`] to its engine and
//! watches [`Outgoing`]. Command ids, wake policies, retries and server
//! versions never reach it.
use crate::{
    HarnessId, ReasoningLevel, RunRequest, SandboxLevel, WorktreeSpec,
    cloud_assets::Asset,
    cloud_launch::Payer,
    cloud_task_commands::{Action, Input, Request, RunSelection, WakePolicy},
    methods,
    session_commands::{AttachmentTransfer, SessionCommandPayload},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Which conversation, and the account and computer it belongs to when the
/// server owns it. Without `cloud` it is on the engine the app talks to.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Conversation {
    pub chat_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cloud: Option<CloudPlace>,
}
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudPlace {
    pub account_id: String,
    pub organization_id: Option<String>,
    pub workspace_id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Intent {
    /// Start a turn.
    Run,
    /// Wait for the running turn to end.
    Queue,
    /// Go into the running turn.
    JoinTurn,
}

/// A file the message carries. Never its bytes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FileRef {
    /// Held by the server until the computer reads it.
    Held(Asset),
    /// Already on the computer that runs the conversation, by its path there.
    Path(String),
}

/// The settings the composer showed when the message was sent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub harness: Option<HarnessId>,
    pub model: Option<String>,
    pub reasoning: Option<ReasoningLevel>,
    #[serde(default)]
    pub model_options: serde_json::Map<String, serde_json::Value>,
    pub sandbox: SandboxLevel,
    #[serde(default)]
    pub plan: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payer: Option<Payer>,
}
impl Settings {
    /// The choice saved with a message. `None` until an agent and a model are
    /// known: the message then uses the conversation's own.
    pub fn selection(&self) -> Option<RunSelection> {
        Some(RunSelection {
            harness: self.harness?,
            model: self.model.clone()?,
            reasoning: self.reasoning,
            model_options: self.model_options.clone(),
            sandbox: self.sandbox,
            payer: self.payer.clone(),
            plan: Some(self.plan),
        })
    }
}

/// What only a conversation on this engine needs.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Place {
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<WorktreeSpec>,
    /// Files this device still has to deliver to the chat's host.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub transfers: Vec<AttachmentTransfer>,
    /// The text as the agent reads it, with the paths of its files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Submission {
    /// Minted once. Sending it again is the same message.
    pub id: String,
    pub conversation: Conversation,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<FileRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<Settings>,
    pub intent: Intent,
    #[serde(default)]
    pub place: Place,
}

/// Where a message this device still holds is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "state",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum OutgoingState {
    Sending,
    /// Unconfirmed for as long as the budget allows. Retry sends it again
    /// under the same id.
    NotSent,
    /// Final: nothing was admitted. `reason` is a sentence to show.
    Refused {
        reason: String,
    },
    /// The conversation has it. Its record takes over from here.
    Accepted {
        #[serde(default)]
        queue_id: Option<String>,
        #[serde(default)]
        revision: Option<i64>,
        #[serde(default)]
        command_id: Option<String>,
        #[serde(default)]
        waiting_for: Option<String>,
    },
}
/// A message handed over by [`Submission`], until its conversation shows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Outgoing {
    pub submission: Submission,
    pub created_at: i64,
    #[serde(flatten)]
    pub state: OutgoingState,
}

/// What a person can do to a message.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "verb",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
pub enum Verb {
    Retry,
    /// Forget a message that was not sent or was refused.
    Dismiss,
    Cancel {
        revision: Option<i64>,
    },
    Move {
        revision: Option<i64>,
        to_index: usize,
    },
    SendNext {
        revision: Option<i64>,
    },
    /// Go into the running turn. `explicit`: the person asked for it, so it
    /// goes in even when it chose other settings than that turn.
    Join {
        revision: Option<i64>,
        explicit: bool,
    },
    /// Answer a question, stop the turn, stop a background task. `messageId`
    /// names the answer itself, minted once.
    Control {
        command: SessionCommandPayload,
    },
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Act {
    pub conversation: Conversation,
    pub message_id: String,
    #[serde(flatten)]
    pub verb: Verb,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchMessages {
    pub conversation: Conversation,
}

/// The request a server with message records takes. The message id is also
/// the command and queue id, so a lost reply is resolved by sending it again,
/// and a sleeping computer is woken for a queued message too.
pub fn message_request(message: &Submission) -> Request {
    let action = if message.intent == Intent::JoinTurn && message.files.is_empty() {
        Action::Submit {
            message_id: message.id.clone(),
            payload: SessionCommandPayload::Steer {
                prompt: message.text.clone(),
                message_id: Some(message.id.clone()),
            },
            attachments: vec![],
            based_on: None,
        }
    } else {
        Action::Queue {
            queue_id: message.id.clone(),
            message_id: message.id.clone(),
            // A steer can't carry files: with them it is the next turn.
            hold_for_turn_end: message.intent != Intent::Run,
            input: message_input(message),
        }
    };
    // A steer is for a turn that runs, so its computer is awake; the server
    // refuses one that asks for a wake.
    let wake = match action {
        Action::Submit { .. } => WakePolicy::PreserveSleep,
        _ => WakePolicy::ExplicitResume,
    };
    Request {
        command_id: message.id.clone(),
        session_id: message.conversation.chat_id.clone(),
        action,
        wake,
    }
}
pub fn message_input(message: &Submission) -> Input {
    let mut input = Input::text(message.text.clone());
    input.run_selection = message.settings.as_ref().and_then(Settings::selection);
    for file in &message.files {
        match file {
            FileRef::Held(asset) => input.attachments.push(asset.clone()),
            FileRef::Path(path) => input.computer_files.push(path.clone()),
        }
    }
    input
}

/// The engine call `message` is for a conversation on that engine. Its
/// document takes the command, so nothing else has to keep it.
pub fn engine_call(message: &Submission) -> Result<(&'static str, Value), &'static str> {
    let chat = &message.conversation.chat_id;
    let files = message
        .files
        .iter()
        .map(|file| match file {
            FileRef::Path(path) => Ok(path.clone()),
            FileRef::Held(_) => Err("Attach this file again, then send."),
        })
        .collect::<Result<Vec<_>, _>>()?;
    if message.intent != Intent::Run {
        return Ok((
            methods::QUEUE_MESSAGE,
            json!({ "chatId": chat, "text": message.text, "attachments": files, "holdForTurnEnd": true }),
        ));
    }
    let place = &message.place;
    let settings = message
        .settings
        .clone()
        .ok_or("Choose an agent, then send again.")?;
    let command = SessionCommandPayload::Run {
        request: RunRequest {
            prompt: place.prompt.as_ref().unwrap_or(&message.text).clone(),
            harness: settings.harness,
            model: settings.model,
            reasoning: settings.reasoning,
            model_options: settings.model_options,
            cwd: place.cwd.clone(),
            sandbox: settings.sandbox,
            plan: settings.plan,
            auto_approve: settings.sandbox == SandboxLevel::DangerFullAccess,
            resume: None,
            attachments: files,
            worktree: place.worktree.clone(),
            mcp: None,
        },
        message_id: message.id.clone(),
    };
    let mut params = json!({ "chatId": chat, "command": command });
    if !place.transfers.is_empty() {
        params["transfers"] = json!(place.transfers);
    }
    Ok((methods::QUEUE_COMMAND, params))
}
/// The engine call `act` is. `None` for verbs only an unsent message has.
pub fn engine_act(act: &Act) -> Option<(&'static str, Value)> {
    let chat = &act.conversation.chat_id;
    let mut params = json!({ "chatId": chat, "id": act.message_id });
    let (method, revision) = match &act.verb {
        Verb::Retry | Verb::Dismiss => return None,
        Verb::Control { command } => {
            return Some((
                methods::QUEUE_COMMAND,
                json!({ "chatId": chat, "command": command }),
            ));
        }
        Verb::Cancel { revision } => (methods::REMOVE_QUEUED_MESSAGE, revision),
        Verb::Move { revision, to_index } => {
            params["toIndex"] = json!(to_index);
            (methods::MOVE_QUEUED_MESSAGE, revision)
        }
        Verb::SendNext { revision } => (methods::SEND_QUEUED_MESSAGE_NOW, revision),
        Verb::Join { revision, explicit } => {
            params["explicit"] = json!(explicit);
            (methods::STEER_QUEUED_MESSAGE_NOW, revision)
        }
    };
    if let Some(revision) = revision {
        params["revision"] = json!(revision);
    }
    Some((method, params))
}
/// What the engine answered to [`engine_call`], as every message is answered.
pub fn engine_accepted(reply: &Value) -> OutgoingState {
    let text = |key: &str| reply[key].as_str().map(str::to_owned);
    OutgoingState::Accepted {
        queue_id: text("id"),
        revision: None,
        command_id: text("commandId"),
        waiting_for: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(intent: Intent) -> Submission {
        Submission {
            id: "m1".into(),
            conversation: Conversation {
                chat_id: "c1".into(),
                cloud: None,
            },
            text: "hello".into(),
            files: vec![],
            settings: Some(Settings {
                harness: Some(HarnessId::ClaudeCode),
                model: Some("claude-sonnet-5".into()),
                reasoning: None,
                model_options: Default::default(),
                sandbox: SandboxLevel::WorkspaceWrite,
                plan: true,
                payer: None,
            }),
            intent,
            place: Place::default(),
        }
    }

    #[test]
    fn every_send_uses_the_message_id_and_wakes_the_computer() {
        for (intent, hold) in [(Intent::Run, false), (Intent::Queue, true)] {
            let request = serde_json::to_value(message_request(&message(intent))).unwrap();
            assert_eq!(request["commandId"], "m1");
            assert_eq!(request["wake"], "explicit-resume");
            assert_eq!(request["action"]["type"], "queue");
            assert_eq!(request["action"]["queueId"], "m1");
            assert_eq!(request["action"]["messageId"], "m1");
            assert_eq!(request["action"]["holdForTurnEnd"], hold);
            assert_eq!(request["action"]["input"]["runSelection"]["plan"], true);
        }
    }

    #[test]
    fn a_steer_joins_the_turn_and_one_with_files_waits_for_it() {
        let mut steer = message(Intent::JoinTurn);
        let request = serde_json::to_value(message_request(&steer)).unwrap();
        assert_eq!(request["action"]["payload"]["kind"], "steer");
        assert_eq!(request["wake"], "preserve-sleep");
        steer.files = vec![FileRef::Path("/data/uploads/1-a.png".into())];
        let request = serde_json::to_value(message_request(&steer)).unwrap();
        assert_eq!(request["action"]["type"], "queue");
        assert_eq!(request["action"]["holdForTurnEnd"], true);
        assert_eq!(
            request["action"]["input"]["computerFiles"],
            json!(["/data/uploads/1-a.png"])
        );
    }

    #[test]
    fn a_saved_message_reads_back_with_its_state() {
        let outgoing = Outgoing {
            submission: message(Intent::Run),
            created_at: 5,
            state: OutgoingState::Refused {
                reason: "No.".into(),
            },
        };
        let saved = serde_json::to_value(&outgoing).unwrap();
        assert_eq!(saved["state"], "refused");
        assert_eq!(serde_json::from_value::<Outgoing>(saved).unwrap(), outgoing);
        let act: Act = serde_json::from_value(json!({
            "conversation":{"chatId":"c1"},"messageId":"m1","verb":"move","revision":2,"toIndex":0
        }))
        .unwrap();
        assert_eq!(
            act.verb,
            Verb::Move {
                revision: Some(2),
                to_index: 0
            }
        );
    }

    #[test]
    fn a_local_message_is_the_command_it_always_was() {
        let mut local = message(Intent::Run);
        local.settings.as_mut().unwrap().sandbox = SandboxLevel::DangerFullAccess;
        local.place.cwd = "/repo".into();
        local.place.prompt = Some("hello\n\nAttached".into());
        let (method, params) = engine_call(&local).unwrap();
        assert_eq!(method, methods::QUEUE_COMMAND);
        let request = &params["command"]["request"];
        assert_eq!(params["command"]["messageId"], "m1");
        assert_eq!(request["prompt"], "hello\n\nAttached");
        assert_eq!(request["cwd"], "/repo");
        assert_eq!(request["plan"], true);
        assert_eq!(request["autoApprove"], true);
        local.intent = Intent::Queue;
        let (method, params) = engine_call(&local).unwrap();
        assert_eq!(method, methods::QUEUE_MESSAGE);
        assert_eq!(params["text"], "hello");
        assert_eq!(params["holdForTurnEnd"], true);
    }
}
