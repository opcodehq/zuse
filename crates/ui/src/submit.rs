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
/// Shown when the server confirmed nothing for as long as a message gets.
const NOT_CONFIRMED: &str = "The cloud didn't confirm this message, so it wasn't sent. Your draft is kept; check your connection, then send it again.";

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

/// When this app started: messages from before it are an earlier run's.
static STARTED: std::sync::LazyLock<i64> =
    std::sync::LazyLock::new(|| chrono::Utc::now().timestamp_millis());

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
    /// quitting; [`Self::taken`] says what became of it.
    pub(crate) async fn hand_over(
        &self,
        executor: &gpui::BackgroundExecutor,
        message: &Submission,
    ) -> Result<Outgoing, String> {
        match self {
            Self::Cloud(target) => {
                let reply = target
                    .controller
                    .client()
                    .call_scoped(methods::SUBMIT_MESSAGE, json!(message))
                    .await
                    .map_err(|error| error.to_string())?;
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

    /// Wait for the conversation to take a message handed over, however long
    /// it has no connection. An error is a sentence to show: the message was
    /// not sent and never will be by itself.
    pub(crate) async fn taken(
        &self,
        executor: &gpui::BackgroundExecutor,
        outgoing: Outgoing,
    ) -> Result<Taken, String> {
        let Submission {
            id, conversation, ..
        } = outgoing.submission;
        self.settled(executor, conversation, id, outgoing.state)
            .await
    }
    /// [`Self::taken`] for a message known only by its id.
    pub(crate) async fn outcome(
        &self,
        executor: &gpui::BackgroundExecutor,
        chat: &str,
        id: &str,
    ) -> Result<Taken, String> {
        let conversation = self.conversation(chat);
        self.settled(executor, conversation, id.into(), OutgoingState::Sending)
            .await
    }
    async fn settled(
        &self,
        executor: &gpui::BackgroundExecutor,
        conversation: Conversation,
        id: String,
        mut state: OutgoingState,
    ) -> Result<Taken, String> {
        loop {
            let reason = match state {
                OutgoingState::Accepted {
                    queue_id,
                    revision,
                    command_id,
                    waiting_for,
                } => {
                    return Ok(Taken {
                        queue_id,
                        revision,
                        command_id,
                        waiting_for,
                    });
                }
                OutgoingState::Refused { reason } => reason,
                OutgoingState::NotSent => NOT_CONFIRMED.to_owned(),
                OutgoingState::Sending => {
                    match self.changed(executor, &conversation, &id).await {
                        Some(next) => {
                            state = next;
                            continue;
                        }
                        // The engine that has it is gone or forgot it; it
                        // still goes, and its record will say so.
                        None => return Ok(Taken::default()),
                    }
                }
            };
            // It goes back to the draft, so nothing here may send it later.
            if let Err(error) = self.act(&conversation.chat_id, &id, Verb::Dismiss).await {
                tracing::warn!(%error, "a message that was not sent could not be dropped");
            }
            return Err(reason);
        }
    }
    /// The messages of `chat` an earlier run of this app sent and no
    /// conversation took yet.
    pub(crate) async fn left_behind(&self, chat: &str) -> Vec<Outgoing> {
        let Self::Cloud(target) = self else {
            return Vec::new();
        };
        let started = *STARTED;
        let watch = json!({ "conversation": self.conversation(chat) });
        let client = target.controller.client();
        let messages = match client
            .subscribe_scoped(methods::WATCH_MESSAGES, watch)
            .await
        {
            Ok(mut messages) => messages.recv().await.unwrap_or_default(),
            Err(error) => {
                tracing::warn!(%chat, %error, "unsent messages could not be listed");
                return Vec::new();
            }
        };
        serde_json::from_value::<Vec<Outgoing>>(messages)
            .unwrap_or_default()
            .into_iter()
            .filter(|message| message.created_at < started)
            .filter(|message| !matches!(message.state, OutgoingState::Accepted { .. }))
            .collect()
    }
    /// The state of message `id` once it is no longer being sent.
    async fn changed(
        &self,
        executor: &gpui::BackgroundExecutor,
        conversation: &Conversation,
        id: &str,
    ) -> Option<OutgoingState> {
        let Self::Cloud(target) = self else {
            return None;
        };
        // The stream ends when the engine is replaced; the next one has the
        // same messages.
        for _ in 0..5 {
            if let Ok(mut messages) = target
                .controller
                .client()
                .subscribe_scoped(
                    methods::WATCH_MESSAGES,
                    json!({ "conversation": conversation }),
                )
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
                        Some(message) if message.state == OutgoingState::Sending => {}
                        found => return found.map(|message| message.state),
                    }
                }
            }
            executor.timer(Duration::from_secs(2)).await;
        }
        None
    }

    pub(crate) async fn send(
        &self,
        executor: &gpui::BackgroundExecutor,
        message: &Submission,
    ) -> Result<Taken, String> {
        let outgoing = self.hand_over(executor, message).await?;
        self.taken(executor, outgoing).await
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
