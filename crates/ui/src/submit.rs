//! How this app hands a message to a conversation, wherever it runs.
//!
//! A conversation on an engine this app is connected to (this computer, a
//! paired one) gets the engine's own queue call, whose answer is its receipt
//! ([`zuse_protocol::methods::local`]). One on a cloud computer goes to this
//! computer's engine, which saves it first, uploads its files, sends it and
//! keeps at it ([`zuse_protocol::methods::outbox`]): the computer may sleep,
//! start or reconnect meanwhile. What became of it is in what the engine
//! says of the conversation ([`Route::watch`]), never in the answer to the
//! send. Nothing here retries a message, wakes a computer or knows a server
//! version.
use crate::state::{AppState, CloudTarget, EngineHandle};
use futures::{FutureExt as _, channel::oneshot, future::Shared};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::Duration;
use zuse_protocol::{
    cloud_task_commands as wire,
    messages::{Act, Content, Receipt, Refusal, Submit, Verb},
    methods::{self, local, outbox},
    session_commands::SessionCommandPayload,
};
use zuse_rpc::{RpcError, RpcSubscription};

pub(crate) use local::{Place, Settings, Taken};
pub(crate) use zuse_protocol::messages::Intent;

/// An engine that doesn't answer a local queue call by then won't.
const ENGINE_ANSWER: Duration = Duration::from_secs(30);
/// This computer's engine may be replaced while it is asked; the same call
/// is then made again.
const ASK_AGAIN: Duration = Duration::from_secs(1);
/// How often an act is asked again when nobody answered it.
const ACT_TRIES: usize = 4;

/// Where a conversation takes messages.
#[derive(Clone)]
pub(crate) enum Route {
    Cloud(CloudTarget),
    Engine(EngineHandle),
}

/// A message for a conversation.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Message {
    /// Minted once. Sending it again is the same message.
    pub(crate) id: String,
    pub(crate) chat: String,
    pub(crate) text: String,
    /// Files the conversation's computer or the server already has, by the
    /// reference their upload returned.
    pub(crate) files: Vec<String>,
    /// Files on this device, which this computer's engine uploads. Only a
    /// cloud conversation takes them.
    pub(crate) local: Vec<outbox::LocalFile>,
    pub(crate) settings: Option<Settings>,
    pub(crate) intent: Intent,
    pub(crate) place: Place,
}

impl Message {
    /// What a cloud conversation is sent.
    fn submit(&self) -> Submit {
        let mut content = Content::text(&self.text);
        for file in &self.files {
            match zuse_engine::cloud::task_commands::parse_asset_ref(file) {
                Ok(asset) => content.attachments.push(asset),
                Err(_) => content.computer_files.push(file.clone()),
            }
        }
        Submit {
            message_id: self.id.clone(),
            content,
            settings: self.selection(),
            intent: self.intent,
        }
    }
    /// The settings it names, if any.
    pub(crate) fn selection(&self) -> Option<zuse_protocol::cloud_task_commands::RunSelection> {
        self.settings.as_ref().and_then(Settings::selection)
    }
    fn local(&self) -> local::Message {
        local::Message {
            id: self.id.clone(),
            chat_id: self.chat.clone(),
            text: self.text.clone(),
            files: self.files.clone(),
            settings: self.settings.clone(),
            intent: self.intent,
            place: self.place.clone(),
        }
    }
}

/// What a refusal of message `id` says to the person: the sentence, its
/// code and the message's reference, which support can look up.
pub(crate) fn refusal_text(refusal: &Refusal, id: &str) -> String {
    let own = match refusal.code.as_str() {
        outbox::FILE_TOO_LARGE => "A file is too large to send.",
        outbox::FILE_UNREADABLE => "A file couldn't be read. Attach it again.",
        outbox::FILE_REFUSED => "A file couldn't be uploaded. Attach it again.",
        code => return zuse_message_trace::code::user_text(code, id),
    };
    let tail = zuse_message_trace::reference::suffix(&refusal.code, id);
    format!("{own}{tail}")
}

/// What Stop was pressed for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum StopTarget {
    /// Whatever the conversation runs: a turn no message of this app names.
    Turn,
    /// The turn of this message, which may not have begun.
    Message(String),
}
impl StopTarget {
    /// Whether both are the same turn, however much is known of it.
    pub(crate) fn is(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Message(id), Self::Message(other)) => id == other,
            _ => true,
        }
    }
}

/// What the server answered to an act.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Acted {
    Receipt(Box<Receipt>),
    /// It was still in this device's outbox, which acts on it.
    Outbox,
}

/// Hand `send` to this computer's engine. It may be saved there already: the
/// same id is the same message, so it is asked until someone answers.
pub(crate) async fn hand_to_outbox(
    controller: &crate::state::Controller,
    executor: &gpui::BackgroundExecutor,
    send: &outbox::Send,
) -> Result<(), String> {
    let send = json!(send);
    loop {
        let reply = controller
            .client()
            .call_scoped(methods::OUTBOX_SEND, send.clone())
            .await;
        match reply {
            Err(RpcError::Closed | RpcError::Transport(_)) => executor.timer(ASK_AGAIN).await,
            Ok(_) => return Ok(()),
            Err(error) => return Err(error.to_string()),
        }
    }
}

/// Every act and queue verb this app asked for, by message, in order: the
/// release gate checks that what it pressed is all that acted on a message.
#[cfg(all(test, feature = "release-gate"))]
pub(crate) static GATE_ACTS: std::sync::Mutex<Vec<(String, String)>> =
    std::sync::Mutex::new(Vec::new());

/// The end of each cloud conversation's line: the newest message sent there.
/// Kept for the app, not a composer: a chat may be closed, or be open twice.
#[derive(Default)]
struct Lines {
    ends: HashMap<outbox::Conversation, After>,
    /// The messages in line, by id.
    handing: HashMap<String, Handed>,
}
/// Ends once the engine has the message; an error when it never got it.
type Handed = Shared<oneshot::Receiver<()>>;
impl gpui::Global for Lines {}
/// The app was started again: nothing stands in line.
#[cfg(test)]
pub(crate) fn started_again(cx: &mut gpui::App) {
    cx.set_global(Lines::default());
}
/// Ends when the message ahead leaves the line. One that leaves before its
/// turn came says whom it was itself behind.
struct After(oneshot::Receiver<Option<After>>);

/// A message's place in its conversation's line, taken when it is sent. The
/// engine gets a conversation's messages one at a time, in that order.
/// Dropped once the engine has the message or it definitely failed.
pub(crate) struct InLine {
    behind: Option<After>,
    leaves: Option<oneshot::Sender<Option<After>>>,
    handed: Option<oneshot::Sender<()>>,
}
impl InLine {
    /// The engine has the message.
    pub(crate) fn handed(&mut self) {
        if let Some(handed) = self.handed.take() {
            let _ = handed.send(());
        }
    }
    /// Wait until every message ahead left the line.
    pub(crate) async fn turn(&mut self) {
        while let Some(ahead) = &mut self.behind {
            self.behind = (&mut ahead.0).await.ok().flatten();
        }
    }
}
impl Drop for InLine {
    fn drop(&mut self) {
        if let Some(leaves) = self.leaves.take() {
            let _ = leaves.send(self.behind.take());
        }
    }
}

impl Route {
    /// Where the conversations of `state`'s computer take messages. A cloud
    /// computer does whether or not it is connected.
    pub(crate) fn of(state: &AppState, cx: &gpui::App) -> Option<Self> {
        state
            .cloud_target(cx)
            .map(Self::Cloud)
            .or_else(|| state.engine().cloned().map(Self::Engine))
    }
    pub(crate) fn of_engine(engine: &EngineHandle) -> Self {
        match engine.cloud_target() {
            Some(target) => Self::Cloud(target),
            None => Self::Engine(engine.clone()),
        }
    }
    pub(crate) fn is_cloud(&self) -> bool {
        matches!(self, Self::Cloud(_))
    }
    /// The settings a message sent this way carries. A cloud computer makes
    /// no suggestions from this device's setting: its server drops the
    /// option from every run, so a message that carried it never matched the
    /// turn it was sent into.
    pub(crate) fn settings(
        &self,
        resolved: crate::pickers::ResolvedRunConfig,
        cx: &gpui::App,
    ) -> Settings {
        let suggestions = crate::settings::current(cx).prompt_suggestions_enabled;
        resolved.settings(!self.is_cloud() && suggestions)
    }
    /// The cloud conversation `chat` is, for this device's outbox.
    pub(crate) fn conversation(&self, chat: &str) -> Option<outbox::Conversation> {
        match self {
            Self::Cloud(target) => Some(outbox::Conversation {
                account_id: target.subject.clone(),
                organization_id: target.organization.clone(),
                workspace_id: target.workspace.clone(),
                session_id: chat.to_owned(),
            }),
            Self::Engine(_) => None,
        }
    }

    /// `message` stands in line in cloud conversation `chat`, behind every
    /// message sent there before. `None` for a conversation on an engine.
    pub(crate) fn line_up(&self, chat: &str, message: &str, cx: &mut gpui::App) -> Option<InLine> {
        let conversation = self.conversation(chat)?;
        let (leaves, after) = oneshot::channel();
        let (handed, engine_has) = oneshot::channel();
        let lines = cx.default_global::<Lines>();
        lines
            .handing
            .retain(|_, handed| handed.clone().now_or_never().is_none());
        lines
            .handing
            .insert(message.to_owned(), engine_has.shared());
        Some(InLine {
            behind: lines.ends.insert(conversation, After(after)),
            leaves: Some(leaves),
            handed: Some(handed),
        })
    }

    /// `message` as this device's outbox takes it; `None` for a conversation
    /// on an engine.
    pub(crate) fn outbox_send(&self, message: &Message) -> Option<outbox::Send> {
        Some(outbox::Send {
            conversation: self.conversation(&message.chat)?,
            submit: message.submit(),
            files: message.local.clone(),
        })
    }

    /// Hand `message` over. Once this returns `Ok` it is safe from this app
    /// quitting. A conversation on an engine has taken it then; a cloud one
    /// is sent it by this computer's engine for as long as that takes, and
    /// [`Self::watch`] says what became of it.
    pub(crate) async fn send(
        &self,
        executor: &gpui::BackgroundExecutor,
        message: &Message,
    ) -> Result<Taken, String> {
        match self {
            Self::Cloud(target) => {
                let send = self
                    .outbox_send(message)
                    .ok_or("not a cloud conversation")?;
                hand_to_outbox(&target.controller, executor, &send).await?;
                Ok(Taken::default())
            }
            Self::Engine(engine) => {
                let (method, params) = local::engine_call(&message.local())?;
                let reply = crate::attachments::call_with_timeout(
                    engine,
                    executor,
                    method,
                    params,
                    ENGINE_ANSWER,
                )
                .await?;
                Ok(local::engine_accepted(&reply))
            }
        }
    }

    /// What this computer's engine says of cloud conversation `chat`, now
    /// and on every change: a stream of [`outbox::Watched`].
    pub(crate) async fn watch(&self, chat: &str) -> Result<RpcSubscription, RpcError> {
        let (Self::Cloud(target), Some(conversation)) = (self, self.conversation(chat)) else {
            return Err(RpcError::BadParams("not a cloud conversation".into()));
        };
        target
            .controller
            .client()
            .subscribe_scoped(methods::OUTBOX_WATCH, json!(outbox::Watch { conversation }))
            .await
    }
    /// The text and files of refused or cancelled message `id` are saved in
    /// a draft: the engine lets go of it.
    pub(crate) async fn ack(&self, chat: &str, id: &str) -> Result<(), RpcError> {
        let (Self::Cloud(target), Some(conversation)) = (self, self.conversation(chat)) else {
            return Ok(());
        };
        let ack = outbox::Ack {
            conversation,
            message_id: id.to_owned(),
        };
        target
            .controller
            .client()
            .call_scoped(methods::OUTBOX_ACK, json!(ack))
            .await
            .map(|_| ())
    }

    /// Act on message `id` of cloud conversation `chat`. Every act can be
    /// asked again, so one nobody answered is.
    pub(crate) async fn act(
        &self,
        executor: &gpui::BackgroundExecutor,
        chat: &str,
        id: &str,
        act: Act,
    ) -> Result<Acted, RpcError> {
        self.act_as(executor, chat, id, act, false).await
    }
    /// Remove message `id`: a cancel that keeps nothing. One this device
    /// still holds is gone once the server confirms it, and its text returns
    /// to no draft.
    pub(crate) async fn remove(
        &self,
        executor: &gpui::BackgroundExecutor,
        chat: &str,
        id: &str,
    ) -> Result<Acted, RpcError> {
        let act = Act {
            verb: Verb::Cancel,
            revision: None,
        };
        self.act_as(executor, chat, id, act, true).await
    }
    async fn act_as(
        &self,
        executor: &gpui::BackgroundExecutor,
        chat: &str,
        id: &str,
        act: Act,
        discard: bool,
    ) -> Result<Acted, RpcError> {
        let Self::Cloud(target) = self else {
            return Err(RpcError::BadParams("This message can't be changed.".into()));
        };
        let params = json!({
            "expectedAccountId": target.subject,
            "expectedOrganizationId": target.organization,
            "workspaceId": target.workspace,
            "sessionId": chat,
            "messageId": id,
            "act": act,
            "discard": discard,
        });
        #[cfg(all(test, feature = "release-gate"))]
        GATE_ACTS
            .lock()
            .unwrap()
            .push((id.to_owned(), params["act"].to_string()));
        let mut tries = 1;
        let reply = loop {
            let reply = target
                .controller
                .client()
                .call_scoped(methods::ACT_ON_MESSAGE, params.clone())
                .await;
            match reply {
                Err(RpcError::Closed | RpcError::Transport(_) | RpcError::Capability(_))
                    if tries < ACT_TRIES =>
                {
                    tries += 1;
                    executor.timer(ASK_AGAIN).await;
                }
                reply => break reply?,
            }
        };
        if reply["outbox"] == true {
            return Ok(Acted::Outbox);
        }
        if let Ok(refusal) = serde_json::from_value::<Refusal>(reply["refusal"].clone()) {
            return Err(RpcError::Failed(refusal_text(&refusal, id)));
        }
        serde_json::from_value(reply["receipt"].clone())
            .map(|receipt| Acted::Receipt(Box::new(receipt)))
            .map_err(|_| RpcError::Failed("The answer could not be read.".into()))
    }

    /// Answer a question, stop the turn or a background task.
    pub(crate) async fn control(
        &self,
        chat: &str,
        command: SessionCommandPayload,
    ) -> Result<Value, RpcError> {
        let id = uuid::Uuid::new_v4().to_string();
        self.control_as(chat, &id, command).await
    }
    /// The same under an id the caller chose.
    pub(crate) async fn control_as(
        &self,
        chat: &str,
        id: &str,
        command: SessionCommandPayload,
    ) -> Result<Value, RpcError> {
        self.control_about(chat, id, id, command).await
    }

    /// Stop the turn of `target` in `chat`, however far it has got. A cloud
    /// chat's Stop names its message and removes nothing: what became of the
    /// message is in the conversation's records or, while this computer's
    /// engine still held it, back in the composer.
    pub(crate) fn stop(
        &self,
        chat: &str,
        target: &StopTarget,
        cx: &gpui::App,
    ) -> impl Future<Output = Result<(), RpcError>> + use<> {
        let (route, chat) = (self.clone(), chat.to_owned());
        let message = match target {
            StopTarget::Turn => None,
            StopTarget::Message(id) => Some(id.clone()),
        };
        let handing = message.as_ref().and_then(|id| {
            let lines = cx.try_global::<Lines>()?;
            lines.handing.get(id).cloned()
        });
        async move {
            // Never ahead of its message: to the server, an id it doesn't
            // know is "whatever runs". One the engine never got is a draft.
            if let Some(handing) = handing
                && handing.await.is_err()
            {
                return Ok(());
            }
            let id = uuid::Uuid::new_v4().to_string();
            let about = message.as_deref().unwrap_or(&id);
            let command = SessionCommandPayload::Interrupt {};
            route.control_about(&chat, &id, about, command).await?;
            Ok(())
        }
    }

    /// `message`: the message `command` is about, else its own id.
    async fn control_about(
        &self,
        chat: &str,
        id: &str,
        message: &str,
        command: SessionCommandPayload,
    ) -> Result<Value, RpcError> {
        let target = match self {
            Self::Engine(engine) => {
                let params = json!({ "chatId": chat, "command": command });
                return engine.client().call(methods::QUEUE_COMMAND, params).await;
            }
            Self::Cloud(target) => target,
        };
        let request = wire::Request {
            command_id: id.to_owned(),
            session_id: chat.to_owned(),
            wake: match command {
                SessionCommandPayload::RespondInput { .. } => wire::WakePolicy::ExplicitResume,
                _ => wire::WakePolicy::PreserveSleep,
            },
            action: wire::Action::Submit {
                message_id: message.to_owned(),
                payload: command,
                attachments: vec![],
                based_on: None,
            },
        };
        target
            .controller
            .client()
            .call_scoped(
                methods::CLOUD_TASK_COMMAND,
                json!({
                    "workspaceId": target.workspace,
                    "expectedAccountId": target.subject,
                    "expectedOrganizationId": target.organization,
                    "request": request,
                }),
            )
            .await
    }

    /// A queue verb by its engine method.
    pub(crate) async fn queue_verb(
        &self,
        executor: &gpui::BackgroundExecutor,
        method: &str,
        params: Value,
    ) -> Result<Value, RpcError> {
        if let Self::Engine(engine) = self {
            #[cfg(all(test, feature = "release-gate"))]
            GATE_ACTS.lock().unwrap().push((
                params["id"].as_str().unwrap_or_default().to_owned(),
                method.to_owned(),
            ));
            return engine.client().call(method, params).await;
        }
        let text = |key: &str| params[key].as_str().unwrap_or_default().to_owned();
        let (verb, done) = match method {
            // The person removed it: it is cancelled and discarded.
            methods::REMOVE_QUEUED_MESSAGE if params["leaseId"].is_null() => {
                self.remove(executor, &text("chatId"), &text("id")).await?;
                return Ok(json!({ "removed": true }));
            }
            methods::MOVE_QUEUED_MESSAGE => (
                Verb::Move {
                    to_index: params["toIndex"].as_u64().unwrap_or_default() as usize,
                },
                "changed",
            ),
            methods::STEER_QUEUED_MESSAGE_NOW => (Verb::JoinTurn, "sent"),
            // An edit is the composer's own act, at the revision it read.
            _ => {
                return Err(RpcError::BadParams(format!(
                    "{method} is no cloud queue verb"
                )));
            }
        };
        let act = Act {
            verb,
            revision: params["revision"].as_i64(),
        };
        let acted = self
            .act(executor, &text("chatId"), &text("id"), act)
            .await?;
        let mut reply = json!({ done: true });
        if let Acted::Receipt(receipt) = acted {
            reply["revision"] = json!(receipt.revision);
            reply["state"] = json!(receipt.state);
        }
        Ok(reply)
    }
}
