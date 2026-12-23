//! How this app hands a message to a conversation, wherever it runs.
//!
//! A conversation on an engine this app is connected to (this computer, a
//! paired one) gets the engine's own queue call. One on a cloud computer goes
//! to this computer's engine, which saves it, sends it to the server and
//! keeps at it ([`zuse_protocol::submit`]): the computer may sleep, start or
//! reconnect meanwhile. Nothing here retries, wakes a computer or knows a
//! server version.
use crate::state::{AppState, CloudTarget, EngineHandle};
use serde_json::{Value, json};
use std::time::Duration;
use zuse_protocol::{
    messages::{SettingsPick, SettingsView},
    methods,
    session_commands::SessionCommandPayload,
    submit::{
        Act, CloudPlace, Conversation, FileRef, Outgoing, OutgoingState, PickSettings, Submission,
        Verb, engine_accepted, engine_act, engine_call,
    },
};
use zuse_rpc::RpcError;

/// An engine that doesn't answer a local queue call by then won't.
const ENGINE_ANSWER: Duration = Duration::from_secs(30);
/// The engine's connection may be replaced during a hand-over; the same
/// message is then handed over again.
const HAND_OVER_TRIES: usize = 4;

/// Where a conversation takes messages.
#[derive(Clone)]
pub(crate) enum Route {
    Cloud(CloudTarget),
    Engine(EngineHandle),
}

/// What a conversation that took a message said about it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Taken {
    /// Its row, when it waits in the queue.
    pub(crate) queue_id: Option<String>,
    pub(crate) revision: Option<i64>,
    pub(crate) command_id: Option<String>,
    /// Why the server holds it, when it does.
    pub(crate) waiting_for: Option<String>,
}

impl From<Taken> for OutgoingState {
    fn from(taken: Taken) -> Self {
        Self::Accepted {
            queue_id: taken.queue_id,
            revision: taken.revision,
            command_id: taken.command_id,
            waiting_for: taken.waiting_for,
        }
    }
}
/// Why a message was not sent. Never a guess: a message nobody confirmed is
/// still on its way.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct NotSent {
    /// A sentence to show.
    pub(crate) reason: String,
    /// The engine keeps it until it is dismissed, which is for whoever has
    /// saved its text somewhere else.
    pub(crate) kept: bool,
}
impl From<String> for NotSent {
    fn from(reason: String) -> Self {
        Self {
            reason,
            kept: false,
        }
    }
}
impl From<&str> for NotSent {
    fn from(reason: &str) -> Self {
        reason.to_owned().into()
    }
}
impl std::fmt::Display for NotSent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.reason)
    }
}
/// What a message's state means for the app; `None` while it is on its way
/// or unconfirmed.
pub(crate) fn settled(state: &OutgoingState) -> Option<Result<Taken, NotSent>> {
    match state.clone() {
        OutgoingState::Sending | OutgoingState::NotSent => None,
        OutgoingState::Accepted {
            queue_id,
            revision,
            command_id,
            waiting_for,
        } => Some(Ok(Taken {
            queue_id,
            revision,
            command_id,
            waiting_for,
        })),
        OutgoingState::Refused { reason } => Some(Err(NotSent { reason, kept: true })),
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
    pub(crate) fn conversation(&self, chat: &str) -> Conversation {
        Conversation {
            chat_id: chat.to_owned(),
            cloud: match self {
                Self::Cloud(target) => Some(CloudPlace {
                    account_id: target.subject.clone(),
                    organization_id: target.organization.clone(),
                    workspace_id: target.workspace.clone(),
                }),
                Self::Engine(_) => None,
            },
        }
    }

    /// Hand `message` over. Once this returns it is safe from this app
    /// quitting; [`Self::next`] says what becomes of it.
    pub(crate) async fn hand_over(
        &self,
        executor: &gpui::BackgroundExecutor,
        message: &Submission,
    ) -> Result<Outgoing, String> {
        match self {
            Self::Cloud(target) => {
                let mut tries = 1;
                let reply = loop {
                    let reply = target
                        .controller
                        .client()
                        .call_scoped(methods::SUBMIT_MESSAGE, json!(message))
                        .await;
                    match reply {
                        // It may be saved already: the same id is the same message.
                        Err(RpcError::Closed | RpcError::Transport(_))
                            if tries < HAND_OVER_TRIES =>
                        {
                            tries += 1;
                            executor.timer(Duration::from_secs(1)).await;
                        }
                        reply => break reply.map_err(|error| error.to_string())?,
                    }
                };
                serde_json::from_value(reply)
                    .map_err(|_| "The message was not confirmed as saved.".to_owned())
            }
            Self::Engine(engine) => {
                let (method, params) = engine_call(message)?;
                let reply = crate::attachments::call_with_timeout(
                    engine,
                    executor,
                    method,
                    params,
                    ENGINE_ANSWER,
                )
                .await?;
                Ok(Outgoing {
                    state: engine_accepted(&reply),
                    created_at: 0,
                    submission: message.clone(),
                })
            }
        }
    }

    /// The messages of `chat` no conversation took yet, whoever sent them and
    /// whenever, those that were refused included.
    pub(crate) async fn left_behind(&self, chat: &str) -> Result<Vec<Outgoing>, String> {
        let Self::Cloud(target) = self else {
            return Ok(Vec::new());
        };
        let watch = json!({ "conversation": self.conversation(chat) });
        let messages = target
            .controller
            .client()
            .subscribe_scoped(methods::WATCH_MESSAGES, watch)
            .await
            .map_err(|error| error.to_string())?
            .recv()
            .await
            .ok_or("the list of unsent messages ended")?;
        Ok(serde_json::from_value::<Vec<Outgoing>>(messages)
            .map_err(|error| error.to_string())?
            .into_iter()
            .filter(|message| !matches!(message.state, OutgoingState::Accepted { .. }))
            .collect())
    }
    /// The next state of message `id` after `state`. `None`: the engine that
    /// had it is gone or forgot it.
    pub(crate) async fn next(
        &self,
        executor: &gpui::BackgroundExecutor,
        chat: &str,
        id: &str,
        state: &OutgoingState,
    ) -> Option<OutgoingState> {
        let Self::Cloud(target) = self else {
            return None;
        };
        let watch = json!({ "conversation": self.conversation(chat) });
        // The stream ends when the engine is replaced; the next one has the
        // same messages.
        for _ in 0..5 {
            if let Ok(mut messages) = target
                .controller
                .client()
                .subscribe_scoped(methods::WATCH_MESSAGES, watch.clone())
                .await
            {
                while let Some(messages) = messages.recv().await {
                    let messages: Vec<Outgoing> = match serde_json::from_value(messages) {
                        Ok(messages) => messages,
                        Err(error) => {
                            tracing::warn!(%error, "outgoing messages could not be read");
                            return None;
                        }
                    };
                    match messages.into_iter().find(|m| m.submission.id == id) {
                        Some(message) if message.state == *state => {}
                        found => return found.map(|message| message.state),
                    }
                }
            }
            executor.timer(Duration::from_secs(2)).await;
        }
        None
    }

    /// Hand `message` over from outside its chat. If it can't be sent, it is
    /// there when the chat is opened.
    pub(crate) async fn send(
        &self,
        executor: &gpui::BackgroundExecutor,
        message: &Submission,
    ) -> Result<(), String> {
        self.hand_over(executor, message).await.map(|_| ())
    }

    /// Act on a message of `chat`.
    pub(crate) async fn act(
        &self,
        chat: &str,
        message: &str,
        verb: Verb,
    ) -> Result<Value, RpcError> {
        let act = Act {
            conversation: self.conversation(chat),
            message_id: message.to_owned(),
            verb,
        };
        match self {
            Self::Cloud(target) => {
                target
                    .controller
                    .client()
                    .call_scoped(methods::ACT_ON_MESSAGE, json!(act))
                    .await
            }
            Self::Engine(engine) => {
                let (method, params) = engine_act(&act)
                    .ok_or_else(|| RpcError::BadParams("Send this message again.".into()))?;
                engine.client().call(method, params).await
            }
        }
    }
    /// Change `chat`'s settings for everyone in it. `Err(true)`: refused;
    /// else the server was not reached.
    pub(crate) async fn pick(&self, chat: &str, pick: SettingsPick) -> Result<SettingsView, bool> {
        let Self::Cloud(target) = self else {
            return Err(true);
        };
        let params = json!(PickSettings {
            conversation: self.conversation(chat),
            pick,
        });
        let reply = target
            .controller
            .client()
            .call_scoped(methods::PICK_CONVERSATION_SETTINGS, params)
            .await
            .map_err(|error| {
                tracing::warn!(%chat, %error, "a settings pick was not saved");
                matches!(error, RpcError::Failed(_))
            })?;
        serde_json::from_value(reply).map_err(|error| {
            tracing::warn!(%chat, %error, "conversation settings could not be read");
            false
        })
    }
    /// Answer a question, stop the turn or a background task.
    pub(crate) async fn control(
        &self,
        chat: &str,
        command: SessionCommandPayload,
    ) -> Result<Value, RpcError> {
        let id = uuid::Uuid::new_v4().to_string();
        self.act(chat, &id, Verb::Control { command }).await
    }

    /// A queue verb by its engine method.
    pub(crate) async fn queue_verb(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        let target = match self {
            Self::Engine(engine) => return engine.client().call(method, params).await,
            Self::Cloud(target) => target,
        };
        let revision = params["revision"].as_i64();
        let verb = match method {
            methods::REMOVE_QUEUED_MESSAGE if params["leaseId"].is_null() => {
                Verb::Cancel { revision }
            }
            methods::MOVE_QUEUED_MESSAGE => Verb::Move {
                revision,
                to_index: params["toIndex"].as_u64().unwrap_or_default() as usize,
            },
            methods::SEND_QUEUED_MESSAGE_NOW => Verb::SendNext { revision },
            methods::STEER_QUEUED_MESSAGE_NOW => Verb::Join {
                revision,
                explicit: params["explicit"].as_bool().unwrap_or(true),
            },
            // An edit holds a lease on the row, which only its own calls do.
            _ => {
                let mut params = params;
                params["cloudCommandId"] = json!(uuid::Uuid::new_v4().to_string());
                return target.command(method, params).await;
            }
        };
        let text = |key: &str| params[key].as_str().unwrap_or_default().to_owned();
        self.act(&text("chatId"), &text("id"), verb).await
    }
}

/// A file by the reference its upload returned.
pub(crate) fn file_ref(path: &str) -> FileRef {
    match zuse_engine::cloud::task_commands::parse_asset_ref(path) {
        Ok(asset) => FileRef::Held(asset),
        Err(_) => FileRef::Path(path.to_owned()),
    }
}
