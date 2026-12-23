//! One way a message leaves this device for a cloud computer.
//!
//! ```text
//! send ─▶ outbox (saved) ─▶ one lane per conversation, in order ─▶ Route
//!                               │  no answer: same id again, backing off
//!                               │  no connection: waits, no clock
//!                               ├─ accepted ─▶ its record takes over
//!                               ├─ refused ──▶ kept until the app has the text
//!                               └─ a minute online unconfirmed ─▶ kept, the next one goes
//!                                     ├─ Retry: the same id again
//!                                     └─ taken back: only once the cloud says it has it not
//! ```
//!
//! `send` saves and returns; it never waits for a computer or a server. The
//! same id is the same message however often it is handed over, so a lost
//! reply is resolved by sending it again. A message leaves the outbox when the
//! conversation has it or the app drops a refused one, never on a guess.
//! Nothing outside [`relayed`] knows
//! that servers have versions.
//!
//! A conversation on this engine needs no outbox: its document already keeps
//! every command across restarts, so [`zuse_protocol::submit::engine_call`]
//! turns the same [`Submission`] into that document's command.
use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
};
use tokio::{
    sync::{Notify, watch},
    time::{Duration, Instant},
};
use tokio_util::task::AbortOnDropHandle;
use zuse_protocol::{
    message_budget as budget,
    messages::SettingsView,
    submit::{Act, Conversation, Outgoing, OutgoingState, PickSettings, Submission, Verb},
};
use zuse_sync::DocsStore;

pub(crate) mod relayed;
#[cfg(test)]
mod tests;

/// Why a route did not take a message.
#[derive(Debug, PartialEq)]
pub(crate) enum RouteError {
    /// It may or may not have it. The same message is sent again.
    NoAnswer(String),
    /// It can't be asked yet (another account is signed in, the computer is
    /// updating). Waiting is not a failure and uses up no time.
    NotYet(&'static str),
    /// Final. A sentence to show.
    Refused(String),
}

impl RouteError {
    pub(crate) fn rpc(self) -> zuse_rpc::RpcError {
        zuse_rpc::RpcError::Failed(match self {
            Self::Refused(reason) => reason,
            Self::NotYet(_) | Self::NoAnswer(_) => {
                "Couldn't reach the cloud. Check your connection, then try again.".into()
            }
        })
    }
}

/// The seam between a message and where its conversation runs.
#[async_trait]
pub(crate) trait Route: Send + Sync {
    /// Hand it over. Must be the same message every time for the same id.
    async fn submit(&self, message: &Submission) -> Result<OutgoingState, RouteError>;
    /// Act on a message the conversation has.
    async fn act(&self, act: &Act) -> Result<Value, RouteError>;
    /// Take back a message that may or may not have arrived. `false`: the
    /// conversation has it and it is past taking back.
    async fn withdraw(&self, act: &Act) -> Result<bool, RouteError>;
    /// Try a message the conversation has once more.
    async fn again(&self, act: &Act) -> Result<Again, RouteError>;
    /// Change the conversation's settings for everyone in it.
    async fn pick(&self, pick: &PickSettings) -> Result<SettingsView, RouteError>;
}

/// What trying a message again came to.
#[derive(Debug)]
pub(crate) enum Again {
    /// The conversation runs it again under its own id.
    Same,
    /// The conversation can't; this copy of it is to be sent.
    New(Box<Submission>),
}

const TAKEN_BACK: &str = "This message wasn't sent. It's back in your draft.";
/// Accepted messages stay listed this long, so a watcher that looks away for
/// a moment still learns that its message was taken.
const REMEMBERED: usize = 32;
/// How long a message waits without a connection before trying anyway: the
/// system may be wrong about it.
const OFFLINE_WAIT: Duration = Duration::from_secs(15);

/// One conversation's messages and the task that sends them.
struct Lane {
    messages: Arc<watch::Sender<Vec<Outgoing>>>,
    changed: Arc<Notify>,
    _worker: AbortOnDropHandle<()>,
}

struct Inner {
    route: Arc<dyn Route>,
    /// `None` where nothing may be written (a browser's engine).
    store: Option<Arc<DocsStore>>,
    lanes: Mutex<HashMap<Conversation, Lane>>,
}
#[derive(Clone)]
pub(crate) struct Submit(Arc<Inner>);

/// The engine's one [`Submit`], made when it is first served.
#[derive(Clone)]
pub(crate) struct Shared {
    store: Arc<DocsStore>,
    submit: Arc<std::sync::OnceLock<Submit>>,
}
impl Shared {
    pub(crate) fn new(store: Arc<DocsStore>) -> Self {
        Self {
            store,
            submit: Arc::default(),
        }
    }
    pub(crate) fn get(&self, auth: crate::cloud::identity::CloudIdentity) -> &Submit {
        self.submit.get_or_init(|| {
            let api = crate::cloud::CloudApi::shared()
                .inspect_err(|error| tracing::warn!(%error, "messages can't reach the cloud"))
                .ok();
            Submit::new(
                Arc::new(relayed::Relayed::new(api, auth)),
                Some(self.store.clone()),
            )
        })
    }
}

impl Submit {
    /// Take up what an earlier run left unconfirmed. Must be called inside a
    /// Tokio runtime.
    pub(crate) fn new(route: Arc<dyn Route>, store: Option<Arc<DocsStore>>) -> Self {
        let submit = Self(Arc::new(Inner {
            route,
            store,
            lanes: Mutex::default(),
        }));
        let saved = submit
            .0
            .store
            .as_ref()
            .map(|store| store.outgoing())
            .transpose()
            .unwrap_or_else(|error| {
                tracing::error!(%error, "unsent messages could not be read");
                None
            });
        for body in saved.unwrap_or_default() {
            match serde_json::from_str::<Outgoing>(&body) {
                Ok(outgoing) => submit.list(outgoing),
                Err(error) => tracing::error!(%error, "an unsent message could not be read"),
            }
        }
        submit
    }

    /// Serve the submit calls for a conversation on a cloud computer.
    pub(crate) async fn handle(
        &self,
        method: &str,
        params: Value,
    ) -> Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
        use zuse_protocol::{methods, submit::WatchMessages};
        use zuse_rpc::{RpcError, RpcReply};
        let bad = |error: serde_json::Error| RpcError::BadParams(error.to_string());
        match method {
            methods::SUBMIT_MESSAGE => {
                let message = serde_json::from_value(params).map_err(bad)?;
                RpcReply::value(&self.send(message).map_err(RpcError::Failed)?)
            }
            methods::ACT_ON_MESSAGE => {
                let act = serde_json::from_value(params).map_err(bad)?;
                RpcReply::value(&self.act(act).await.map_err(RouteError::rpc)?)
            }
            methods::PICK_CONVERSATION_SETTINGS => {
                let pick = serde_json::from_value(params).map_err(bad)?;
                match self.0.route.pick(&pick).await {
                    Ok(view) => RpcReply::value(&view),
                    Err(RouteError::Refused(reason)) => Err(RpcError::Failed(reason)),
                    // Not a refusal: the app keeps the pick and tries again.
                    Err(error) => Err(RpcError::Transport(format!("{error:?}"))),
                }
            }
            _ => {
                let watch: WatchMessages = serde_json::from_value(params).map_err(bad)?;
                Ok(RpcReply::Stream(
                    self.watch(&watch.conversation)
                        .map(|messages| serde_json::json!(messages))
                        .boxed(),
                ))
            }
        }
    }

    fn lanes(&self) -> MutexGuard<'_, HashMap<Conversation, Lane>> {
        self.0.lanes.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn lane<R>(&self, conversation: &Conversation, use_lane: impl FnOnce(&Lane) -> R) -> R {
        let mut lanes = self.lanes();
        let lane = lanes.entry(conversation.clone()).or_insert_with(|| {
            let messages = Arc::new(watch::Sender::new(Vec::new()));
            let changed = Arc::new(Notify::new());
            let worker = Worker {
                route: self.0.route.clone(),
                store: self.0.store.clone(),
                messages: messages.clone(),
                changed: changed.clone(),
            };
            Lane {
                messages,
                changed,
                _worker: AbortOnDropHandle::new(tokio::spawn(worker.run())),
            }
        });
        use_lane(lane)
    }
    fn list(&self, outgoing: Outgoing) {
        self.lane(&outgoing.submission.conversation.clone(), |lane| {
            lane.messages
                .send_modify(|messages| messages.push(outgoing));
            lane.changed.notify_one();
        });
    }

    /// Save the message on this device and return. Sending goes on by itself.
    /// An id already used returns that message.
    pub(crate) fn send(&self, submission: Submission) -> Result<Outgoing, String> {
        if submission.id.is_empty() || submission.id.len() > 128 {
            return Err("This message has no identity. Send it again.".into());
        }
        if submission.text.trim().is_empty() && submission.files.is_empty() {
            return Err("Write a message first.".into());
        }
        let known = self.lane(&submission.conversation, |lane| {
            find(&lane.messages.borrow(), &submission.id).cloned()
        });
        if let Some(known) = known {
            return Ok(known);
        }
        let outgoing = Outgoing {
            submission,
            created_at: chrono::Utc::now().timestamp_millis(),
            state: OutgoingState::Sending,
        };
        save(self.0.store.as_deref(), &outgoing).map_err(|error| {
            tracing::error!(%error, "a message could not be saved before sending");
            "This message couldn't be saved on this device. Free up disk space, then send it again."
                .to_owned()
        })?;
        self.list(outgoing.clone());
        Ok(outgoing)
    }

    /// Retry, cancel or move a message, wherever it is by now.
    pub(crate) async fn act(&self, act: Act) -> Result<Value, RouteError> {
        let held = self.lane(&act.conversation, |lane| {
            find(&lane.messages.borrow(), &act.message_id).cloned()
        });
        let held = held.filter(|held| !matches!(held.state, OutgoingState::Accepted { .. }));
        match (&act.verb, held) {
            (Verb::Retry, Some(held)) => {
                self.put(&held.submission, OutgoingState::Sending);
                Ok(serde_json::json!({ "messageId": act.message_id }))
            }
            (Verb::Retry, None) => {
                let id = match self.0.route.again(&act).await? {
                    Again::Same => act.message_id,
                    Again::New(again) => {
                        let id = again.id.clone();
                        self.send(*again).map_err(RouteError::Refused)?;
                        id
                    }
                };
                Ok(serde_json::json!({ "messageId": id }))
            }
            (Verb::Dismiss | Verb::Cancel { .. } | Verb::TakeBack, Some(held))
                if matches!(held.state, OutgoingState::Refused { .. }) =>
            {
                if act.verb != Verb::TakeBack {
                    self.forget(&held.submission);
                }
                Ok(serde_json::json!({ "removed": true }))
            }
            (Verb::Dismiss | Verb::Cancel { .. } | Verb::TakeBack, Some(held)) => {
                // Nothing sends it while the cloud is asked, and it stays
                // saved until there is an answer.
                self.put(&held.submission, OutgoingState::NotSent);
                let removed = self.0.route.withdraw(&act).await?;
                if !removed {
                    self.put(&held.submission, arrived(&held.submission));
                } else if act.verb == Verb::TakeBack {
                    let reason = TAKEN_BACK.to_owned();
                    self.put(&held.submission, OutgoingState::Refused { reason });
                } else {
                    self.forget(&held.submission);
                }
                Ok(serde_json::json!({ "removed": removed }))
            }
            (_, Some(_)) => Err(RouteError::Refused(
                "This message is still being sent. Try again in a moment.".into(),
            )),
            (_, None) => self.0.route.act(&act).await,
        }
    }
    /// Give a message a new state, here and on disk.
    fn put(&self, message: &Submission, state: OutgoingState) {
        self.lane(&message.conversation, |lane| {
            settle(&lane.messages, self.0.store.as_deref(), &message.id, state);
            lane.changed.notify_one();
        });
    }
    fn forget(&self, message: &Submission) {
        if let Some(store) = &self.0.store
            && let Err(error) = store.remove_outgoing(&message.id)
        {
            tracing::error!(%error, "a dropped message could not be removed");
        }
        self.lane(&message.conversation, |lane| {
            lane.messages.send_modify(|messages| {
                messages.retain(|held| held.submission.id != message.id);
            });
            lane.changed.notify_one();
        });
    }

    /// Every message of a conversation this device still holds, in the order
    /// they were sent, now and whenever one changes.
    pub(crate) fn watch(&self, conversation: &Conversation) -> BoxStream<'static, Vec<Outgoing>> {
        let messages = self.lane(conversation, |lane| lane.messages.subscribe());
        futures::stream::unfold((messages, true), |(mut messages, first)| async move {
            if !first {
                messages.changed().await.ok()?;
            }
            let now = messages.borrow_and_update().clone();
            Some((now, (messages, false)))
        })
        .boxed()
    }
}

fn find<'a>(messages: &'a [Outgoing], id: &str) -> Option<&'a Outgoing> {
    messages.iter().find(|message| message.submission.id == id)
}
fn save(store: Option<&DocsStore>, outgoing: &Outgoing) -> anyhow::Result<()> {
    if let Some(store) = store {
        store.save_outgoing(&outgoing.submission.id, &serde_json::to_string(outgoing)?)?;
    }
    Ok(())
}

struct Worker {
    route: Arc<dyn Route>,
    store: Option<Arc<DocsStore>>,
    messages: Arc<watch::Sender<Vec<Outgoing>>>,
    changed: Arc<Notify>,
}
impl Worker {
    async fn run(self) {
        loop {
            let next = self
                .messages
                .borrow()
                .iter()
                .find(|message| message.state == OutgoingState::Sending)
                .map(|message| message.submission.clone());
            match next {
                Some(message) => {
                    let state = self.deliver(&message).await;
                    if let Some(state) = state.filter(|_| self.still_sending(&message.id)) {
                        settle(&self.messages, self.store.as_deref(), &message.id, state);
                    }
                }
                None => self.changed.notified().await,
            }
        }
    }
    fn still_sending(&self, id: &str) -> bool {
        find(&self.messages.borrow(), id)
            .is_some_and(|message| message.state == OutgoingState::Sending)
    }
    /// Send one message until it is answered or its time is up. `None` when
    /// the person took it back meanwhile.
    async fn deliver(&self, message: &Submission) -> Option<OutgoingState> {
        let mut online = zuse_sync::wake::subscribe_online();
        let mut woke = zuse_sync::wake::subscribe();
        let mut unanswered = Duration::ZERO;
        let mut retries = 0;
        loop {
            // Only what happens during the wait below cuts it short.
            while online.try_recv().is_ok() {}
            while woke.try_recv().is_ok() {}
            let started = Instant::now();
            let attempt = tokio::select! {
                biased;
                () = self.taken_back(&message.id) => return None,
                attempt = tokio::time::timeout(budget::ATTEMPT, self.route.submit(message)) => attempt,
            };
            let (wait, counts) = match attempt {
                Ok(Ok(state)) => return Some(state),
                Ok(Err(RouteError::Refused(reason))) => {
                    return Some(OutgoingState::Refused { reason });
                }
                Ok(Err(RouteError::NotYet(reason))) => {
                    tracing::info!(message = %message.id, reason, "a message waits to be sent");
                    (budget::backoff(u32::MAX), false)
                }
                Ok(Err(RouteError::NoAnswer(error))) => {
                    retries += 1;
                    tracing::info!(message = %message.id, retries, %error, "a message was not confirmed; sending it again");
                    (budget::backoff(retries), true)
                }
                Err(_) => {
                    retries += 1;
                    tracing::info!(message = %message.id, retries, "a message got no answer; sending it again");
                    (budget::backoff(retries), true)
                }
            };
            // The time without a connection is nobody's failure.
            let offline = zuse_sync::wake::path_is_offline();
            let wait = if offline { OFFLINE_WAIT } else { wait };
            tokio::select! {
                () = self.taken_back(&message.id) => return None,
                () = tokio::time::sleep(wait) => {}
                Ok(()) = online.recv() => retries = 0,
                Ok(()) = woke.recv() => retries = 0,
            }
            if counts && !offline {
                unanswered += started.elapsed();
                if unanswered >= budget::CONFIRM {
                    tracing::warn!(message = %message.id, "a message was not confirmed in time");
                    return Some(OutgoingState::NotSent);
                }
            }
        }
    }
    async fn taken_back(&self, id: &str) {
        let mut messages = self.messages.subscribe();
        while self.still_sending(id) {
            if messages.changed().await.is_err() {
                return;
            }
        }
    }
}

/// The state of a message its conversation turned out to have.
pub(crate) fn arrived(message: &Submission) -> OutgoingState {
    OutgoingState::Accepted {
        queue_id: (message.intent == zuse_protocol::submit::Intent::Queue)
            .then(|| message.id.clone()),
        revision: None,
        command_id: Some(message.id.clone()),
        waiting_for: None,
    }
}

/// Record what became of a message. An accepted one is the conversation's:
/// it leaves the disk and stays listed for a while.
fn settle(
    messages: &watch::Sender<Vec<Outgoing>>,
    store: Option<&DocsStore>,
    id: &str,
    state: OutgoingState,
) {
    let accepted = |state: &OutgoingState| matches!(state, OutgoingState::Accepted { .. });
    if let Some(store) = store {
        let saved = if accepted(&state) {
            store.remove_outgoing(id).map_err(Into::into)
        } else {
            find(&messages.borrow(), id).map_or(Ok(()), |held| {
                save(
                    Some(store),
                    &Outgoing {
                        state: state.clone(),
                        ..held.clone()
                    },
                )
            })
        };
        if let Err(error) = saved {
            // Sent again after a restart, under the same id.
            tracing::error!(%error, "a message's outcome could not be saved");
        }
    }
    messages.send_modify(|messages| {
        if let Some(held) = messages.iter_mut().find(|held| held.submission.id == id) {
            held.state = state;
        }
        let mut extra = messages
            .iter()
            .filter(|held| accepted(&held.state))
            .count()
            .saturating_sub(REMEMBERED);
        messages.retain(|held| {
            let drop = extra > 0 && accepted(&held.state);
            extra -= usize::from(drop);
            !drop
        });
    });
}
