//! A conversation on this engine: its document is the outbox, so a message
//! becomes the document's own command at once.
use serde_json::{Value, json};
use zuse_protocol::{
    RunRequest, SandboxLevel, methods,
    session_commands::SessionCommandPayload,
    submit::{Act, FileRef, Intent, OutgoingState, Submission, Verb},
};

fn paths(message: &Submission) -> Result<Vec<String>, String> {
    message
        .files
        .iter()
        .map(|file| match file {
            FileRef::Path(path) => Ok(path.clone()),
            FileRef::Held(_) => Err("Attach this file again, then send.".into()),
        })
        .collect()
}
/// The engine call `message` is on this device.
pub(crate) fn call(message: Submission) -> Result<(&'static str, Value), String> {
    let chat = message.conversation.chat_id.clone();
    let files = paths(&message)?;
    if message.intent != Intent::Run {
        return Ok((
            methods::QUEUE_MESSAGE,
            json!({ "chatId": chat, "text": message.text, "attachments": files, "holdForTurnEnd": true }),
        ));
    }
    let place = message.place;
    let settings = message
        .settings
        .ok_or("Choose an agent, then send again.")?;
    let command = SessionCommandPayload::Run {
        request: RunRequest {
            prompt: place.prompt.unwrap_or(message.text),
            harness: settings.harness,
            model: settings.model,
            reasoning: settings.reasoning,
            model_options: settings.model_options,
            cwd: place.cwd,
            sandbox: settings.sandbox,
            plan: settings.plan,
            auto_approve: settings.sandbox == SandboxLevel::DangerFullAccess,
            resume: None,
            attachments: files,
            worktree: place.worktree,
            mcp: None,
        },
        message_id: message.id,
    };
    let mut params = json!({ "chatId": chat, "command": command });
    if !place.transfers.is_empty() {
        params["transfers"] = json!(place.transfers);
    }
    Ok((methods::QUEUE_COMMAND, params))
}
/// What the document answered, as every route answers.
pub(crate) fn accepted(reply: &Value) -> OutgoingState {
    let text = |key: &str| reply[key].as_str().map(str::to_owned);
    OutgoingState::Accepted {
        queue_id: text("id"),
        revision: None,
        command_id: text("commandId"),
        waiting_for: None,
    }
}
/// The queue call a verb is. `None` for verbs only an unsent message has.
pub(crate) fn act(act: &Act) -> Option<(&'static str, Value)> {
    let mut params = json!({ "chatId": act.conversation.chat_id, "id": act.message_id });
    let (method, revision) = match &act.verb {
        Verb::Retry | Verb::Dismiss => return None,
        Verb::Cancel { revision } => (methods::REMOVE_QUEUED_MESSAGE, revision),
        Verb::Move { revision, to_index } => {
            params["toIndex"] = json!(to_index);
            (methods::MOVE_QUEUED_MESSAGE, revision)
        }
        Verb::SendNext { revision } => (methods::SEND_QUEUED_MESSAGE_NOW, revision),
        Verb::Join { revision } => (methods::STEER_QUEUED_MESSAGE_NOW, revision),
    };
    if let Some(revision) = revision {
        params["revision"] = json!(revision);
    }
    Some((method, params))
}
