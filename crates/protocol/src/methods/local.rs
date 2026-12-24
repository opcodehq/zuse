//! A message for a conversation on the engine an app is connected to (this
//! computer, a paired one). Its document keeps every command across
//! restarts, so the message is the engine's own queue call and that call's
//! answer is its receipt: no outbox.
use crate::{
    HarnessId, ReasoningLevel, RunRequest, SandboxLevel, WorktreeSpec,
    cloud_launch::Payer,
    cloud_task_commands::RunSelection,
    messages::Intent,
    methods,
    session_commands::{AttachmentTransfer, SessionCommandPayload},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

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
pub struct Message {
    /// Minted once. Sending it again is the same message.
    pub id: String,
    pub chat_id: String,
    pub text: String,
    /// Paths on the engine's computer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<Settings>,
    pub intent: Intent,
    #[serde(default)]
    pub place: Place,
}

/// The engine call `message` is.
pub fn engine_call(message: &Message) -> Result<(&'static str, Value), &'static str> {
    let chat = &message.chat_id;
    let place = &message.place;
    match message.intent {
        Intent::Run => {}
        Intent::Queue => {
            return Ok((
                methods::QUEUE_MESSAGE,
                json!({ "chatId": chat, "text": message.text, "attachments": message.files, "holdForTurnEnd": true }),
            ));
        }
        // Into the running turn as it is: the engine's steer, which starts a
        // turn of its own when none runs. It has no queue row.
        Intent::JoinTurn => {
            let command = SessionCommandPayload::Steer {
                prompt: place.prompt.as_ref().unwrap_or(&message.text).clone(),
                message_id: Some(message.id.clone()),
            };
            return Ok((
                methods::QUEUE_COMMAND,
                json!({ "chatId": chat, "command": command }),
            ));
        }
    }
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
            attachments: message.files.clone(),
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
/// What the engine answered to [`engine_call`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Taken {
    /// Its row, when it waits in the queue.
    pub queue_id: Option<String>,
    pub command_id: Option<String>,
}
pub fn engine_accepted(reply: &Value) -> Taken {
    let text = |key: &str| reply[key].as_str().map(str::to_owned);
    Taken {
        queue_id: text("id"),
        command_id: text("commandId"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_local_message_is_the_command_it_always_was() {
        let mut local = Message {
            id: "m1".into(),
            chat_id: "c1".into(),
            text: "hello".into(),
            files: vec![],
            settings: Some(Settings {
                harness: Some(HarnessId::ClaudeCode),
                model: Some("claude-sonnet-5".into()),
                reasoning: None,
                model_options: Default::default(),
                sandbox: SandboxLevel::DangerFullAccess,
                plan: true,
                payer: None,
            }),
            intent: Intent::Run,
            place: Place {
                cwd: "/repo".into(),
                prompt: Some("hello\n\nAttached".into()),
                ..Place::default()
            },
        };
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
        local.intent = Intent::JoinTurn;
        let (method, params) = engine_call(&local).unwrap();
        assert_eq!(method, methods::QUEUE_COMMAND);
        assert_eq!(params["command"]["kind"], "steer");
        assert_eq!(params["command"]["prompt"], "hello\n\nAttached");
        assert_eq!(params["command"]["messageId"], "m1");
        assert_eq!(
            engine_accepted(&json!({"id":"q1","commandId":"c9"})),
            Taken {
                queue_id: Some("q1".into()),
                command_id: Some("c9".into())
            }
        );
    }
}
