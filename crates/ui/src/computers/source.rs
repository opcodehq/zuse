//! Another computer as a data source for this window.
//!
//! The window has one state, this computer's `AppState`. Every other
//! computer is a [`RemoteComputerSource`]: its engine client (with the
//! connection's routes, health and identity checks), the chat list its
//! sidebar rows are drawn from, the transcript stream of the one chat open
//! on it (chosen by [`ChatRef`]), and the messages held for it while it is
//! offline (also by [`ChatRef`]). It holds no window UI: no selection, no
//! tabs, no panels.
//!
//! Code that reads "a computer's chats" takes a [`ChatSource`], this
//! computer's state or another computer's source, and never needs to know
//! which.

use super::ChatRef;
use crate::state::{AppState, EngineHandle};
use crate::submit::{Intent, Message, Place, Route};
use gpui::{App, Context, Entity, EventEmitter, Subscription, Task};
use std::collections::{BTreeMap, HashMap};
use zuse_protocol::capabilities;

/// A message Send was pressed on in one of this computer's chats while it
/// was offline. It goes once the computer is back, whichever chat is open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HeldMessage {
    pub(crate) text: String,
}

/// What happened to a held message the source sent itself (its chat was
/// not open when its computer came back).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum HeldEvent {
    /// It went: the chat's draft that still reads `text` can go.
    Sent { chat: ChatRef, text: String },
    /// Its computer refused it: it stays a draft, with `error` shown.
    Failed {
        chat: ChatRef,
        text: String,
        error: String,
    },
}

/// One other computer's data, as this window reads and addresses it.
pub(crate) struct RemoteComputerSource {
    key: String,
    /// The engine client and the data it keeps current: the connection
    /// (routes, reconnect, health, identity), the chat list, projects and
    /// devices, and the transcript of the chat open here.
    client: Entity<AppState>,
    /// The chat whose transcript streams: the one open in this computer's
    /// conversation, if it is in front. At most one.
    open: Option<String>,
    /// Messages held until this computer is back, by chat (the computer is
    /// this one, so the chat id is the whole `ChatRef`).
    held: BTreeMap<String, HeldMessage>,
    /// The engine its forwarded ports go through.
    forwards: Option<EngineHandle>,
    /// Held messages on their way to the engine.
    sending: HashMap<String, Task<()>>,
    // Only a settled, connected transcript is eligible for coalescing.
    last_revision: Option<u64>,
    sidebar_refresh: Option<Task<()>>,
    _client: Subscription,
}

impl EventEmitter<HeldEvent> for RemoteComputerSource {}

impl RemoteComputerSource {
    pub(crate) fn new(key: String, client: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        client.update(cx, |state, _| {
            state.hosted_on_remote_computer = true;
        });
        let observation = cx.observe(&client, |this: &mut Self, client, cx| {
            let state = client.read(cx);
            let revision = (this.open.is_some()
                && this.open == state.selected_chat
                && state.transcript_replayed
                && !state.workspace_content_revoked
                && state.connection == crate::state::ConnectionStatus::Ready)
                .then_some(state.transcript_revision);
            let engine = state.engine().cloned();
            let streaming = matches!((this.last_revision, revision), (Some(a), Some(b)) if a != b);
            this.last_revision = revision;
            // A chat the client let go (archived, deleted) is no longer open.
            if state.selected_chat.is_none() {
                this.open = None;
            }
            this.follow_engine(engine, cx);
            this.release_held(cx);
            // Transcript and composer observe the client directly. Only coalesce
            // the secondary fan-out to the window (alerts and merged sidebar).
            // Never restart a pending timer: the last revision must be seen.
            if !streaming {
                this.sidebar_refresh = None;
                cx.notify();
            } else if this.sidebar_refresh.is_none() {
                this.sidebar_refresh = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(100))
                        .await;
                    let _ = this.update(cx, |source, cx| {
                        source.sidebar_refresh = None;
                        cx.notify();
                    });
                }));
            }
        });
        let client_engine = client.read(cx).engine().cloned();
        // Its forwarded ports hold its connection: let both go with it.
        cx.on_release(|this, cx| {
            for engine in [this.forwards.take(), this.engine(cx)]
                .into_iter()
                .flatten()
            {
                crate::port_forward::forget(&engine, cx);
            }
        })
        .detach();
        Self {
            key,
            last_revision: None,
            sidebar_refresh: None,
            client,
            open: None,
            held: BTreeMap::new(),
            forwards: client_engine,
            sending: HashMap::new(),
            _client: observation,
        }
    }

    /// Its key in [`super::Computers`].
    pub(crate) fn key(&self) -> &str {
        &self.key
    }

    /// The engine client and the data it keeps current. Views of this
    /// computer's open chat (transcript, composer, terminals) render from it.
    pub(crate) fn client(&self) -> &Entity<AppState> {
        &self.client
    }

    /// A connection opened afresh is a new engine. Forwards through the one
    /// it replaced can't work again, and would keep their ports taken here.
    fn follow_engine(&mut self, engine: Option<EngineHandle>, cx: &mut App) {
        let Some(engine) = engine else { return };
        if let Some(old) = self.forwards.replace(engine.clone())
            && !old.same_engine(&engine)
        {
            crate::port_forward::forget(&old, cx);
        }
    }

    pub(crate) fn engine(&self, cx: &App) -> Option<EngineHandle> {
        self.client.read(cx).engine().cloned()
    }

    /// Two connections turned out to be the same computer: this one is now
    /// known by `key`.
    pub(crate) fn rekey(&mut self, key: String) {
        self.key = key;
    }

    /// The chat open on this computer, the one whose transcript streams.
    pub(crate) fn open_chat(&self) -> Option<ChatRef> {
        self.open
            .as_ref()
            .map(|chat| ChatRef::new(self.key.clone(), chat.clone()))
    }

    /// Open `chat` (one of this computer's) and stream its transcript, or
    /// stop streaming with `None`. A chat on another computer is refused.
    pub(crate) fn open(&mut self, chat: Option<&ChatRef>, cx: &mut Context<Self>) {
        let chat = match chat {
            Some(chat) if chat.computer != self.key => {
                tracing::warn!(
                    computer = %self.key,
                    chat = %chat.storage_key(),
                    "refused to open another computer's chat"
                );
                return;
            }
            Some(chat) => Some(chat.chat.clone()),
            None => None,
        };
        self.open_id(chat, cx);
    }

    /// [`Self::open`] by chat id on this computer.
    pub(crate) fn open_id(&mut self, chat: Option<String>, cx: &mut Context<Self>) {
        self.sidebar_refresh = None;
        self.last_revision = None;
        self.open = chat.clone().filter(|chat| !chat.is_empty());
        self.client.update(cx, |client, cx| {
            if client.selected_chat != chat {
                client.select_chat(chat, cx);
            }
            cx.notify();
        });
        // A chat left with a message held goes out from here now.
        self.release_held(cx);
        cx.notify();
    }

    /// The message held for `chat`, if any.
    pub(crate) fn held(&self, chat: &str) -> Option<&HeldMessage> {
        self.held.get(chat)
    }

    /// Every chat with a held message.
    pub(crate) fn held_chats(&self) -> impl Iterator<Item = ChatRef> + '_ {
        self.held
            .keys()
            .map(|chat| ChatRef::new(self.key.clone(), chat.clone()))
    }

    /// Hold `text` for `chat` until this computer is back. Only a person's
    /// own computer holds one: a cloud computer's messages go to the server.
    pub(crate) fn hold(&mut self, chat: String, text: String, cx: &mut Context<Self>) {
        if chat.is_empty() {
            return;
        }
        self.held.insert(chat, HeldMessage { text });
        cx.notify();
    }

    /// Don't send `chat`'s held message: it stays a draft.
    pub(crate) fn cancel_held(&mut self, chat: &str, cx: &mut Context<Self>) {
        self.sending.remove(chat);
        if self.held.remove(chat).is_some() {
            cx.notify();
        }
    }

    /// Take `chat`'s held message to send it another way (its chat is open
    /// and its composer sends it).
    pub(crate) fn take_held(&mut self, chat: &str, cx: &mut Context<Self>) -> Option<HeldMessage> {
        self.sending.remove(chat);
        let held = self.held.remove(chat);
        if held.is_some() {
            cx.notify();
        }
        held
    }

    /// Whether this computer answers again, so held messages may go.
    pub(crate) fn back(&self, cx: &App) -> bool {
        let client = self.client.read(cx);
        client.engine().is_some() && !client.computer_offline()
    }

    /// This computer is back: send each held message whose chat is not
    /// open (the open chat's composer sends its own, once the chat's
    /// configuration is read again). It goes to the chat's queue, which the
    /// chat's host sends at once when idle, or after the running turn.
    fn release_held(&mut self, cx: &mut Context<Self>) {
        if self.held.is_empty() || !self.back(cx) {
            return;
        }
        let Some(engine) = self.engine(cx) else {
            return;
        };
        if !engine
            .engine_info()
            .supports(capabilities::MESSAGE_QUEUE_V1)
        {
            return;
        }
        let ready: Vec<(String, HeldMessage)> = {
            let client = self.client.read(cx);
            self.held
                .iter()
                .filter(|(chat, _)| self.open.as_deref() != Some(chat.as_str()))
                .filter(|(chat, _)| !self.sending.contains_key(chat.as_str()))
                .filter(|(chat, _)| {
                    client.chat_host_supports(chat, capabilities::MESSAGE_QUEUE_V1)
                        && client
                            .chats
                            .iter()
                            .any(|row| row.id == **chat && !row.archived)
                })
                .map(|(chat, held)| (chat.clone(), held.clone()))
                .collect()
        };
        for (chat, held) in ready {
            let engine = engine.clone();
            let route = Route::of_engine(&engine);
            let message = Message {
                id: uuid::Uuid::new_v4().to_string(),
                chat: chat.clone(),
                text: held.text.clone(),
                files: Vec::new(),
                local: Vec::new(),
                settings: None,
                intent: Intent::Queue,
                place: Place::default(),
            };
            let task_chat = chat.clone();
            let task = cx.spawn(async move |this, cx| {
                let result = route.send(cx.background_executor(), &message).await;
                this.update(cx, |this, cx| {
                    this.sending.remove(&task_chat);
                    // Cancelled, edited or sent another way meanwhile.
                    if this.held.get(&task_chat) != Some(&held) {
                        return;
                    }
                    this.held.remove(&task_chat);
                    let chat = ChatRef::new(this.key.clone(), task_chat.clone());
                    match result {
                        Ok(_) => cx.emit(HeldEvent::Sent {
                            chat,
                            text: held.text.clone(),
                        }),
                        Err(error) => {
                            tracing::warn!(%error, "held message refused");
                            cx.emit(HeldEvent::Failed {
                                chat,
                                text: held.text.clone(),
                                error: format!("Send failed: {error}"),
                            })
                        }
                    }
                    cx.notify();
                })
                .ok();
            });
            self.sending.insert(chat, task);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};
    use std::time::Duration;

    fn engine() -> EngineHandle {
        let (send, _requests) = tokio::sync::mpsc::channel(1);
        let (_reply, receive) = tokio::sync::mpsc::channel(1);
        EngineHandle::from_test_client(zuse_rpc::RpcClient::new(send, receive))
    }

    #[gpui::test]
    fn forwards_end_when_a_fresh_engine_replaces_theirs(cx: &mut TestAppContext) {
        use crate::port_forward::{forwards_of, hold, listening};
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _entered = runtime.enter();
        let (first, second) = (engine(), engine());
        let client = cx.new(|_| AppState::new());
        client.update(cx, |state, _| state.set_test_engine(first.clone()));
        let source = cx.new(|cx| RemoteComputerSource::new("peer".into(), client.clone(), cx));
        let forward = runtime.block_on(listening(&first, 3000));
        cx.update(|cx| hold(&first, 3000, forward, cx));
        // The same engine, reconnected or not, keeps its forwards.
        client.update(cx, |_, cx| cx.notify());
        assert_eq!(cx.update(|cx| forwards_of(&first, cx).len()), 1);
        client.update(cx, |state, cx| {
            state.set_test_engine(second.clone());
            cx.notify();
        });
        assert!(cx.update(|cx| forwards_of(&first, cx).is_empty()));

        let forward = runtime.block_on(listening(&second, 3000));
        cx.update(|cx| hold(&second, 3000, forward, cx));
        // Entities are released when an update ends.
        cx.update(|_| drop(source));
        assert!(cx.update(|cx| forwards_of(&second, cx).is_empty()));
    }

    #[gpui::test]
    fn stream_refresh_has_a_deadline_and_selection_loss_flushes_it(cx: &mut TestAppContext) {
        let client = cx.new(|_| AppState::new());
        let source = cx.new(|cx| RemoteComputerSource::new("peer".into(), client.clone(), cx));
        source.update(cx, |source, _| source.open = Some("chat".into()));
        let count = cx.new(|cx| {
            cx.observe(&source, |count: &mut usize, _, _| *count += 1)
                .detach();
            0usize
        });
        client.update(cx, |state, cx| {
            state.connection = crate::state::ConnectionStatus::Ready;
            state.selected_chat = Some("chat".into());
            state.transcript_replayed = true;
            cx.notify();
        });
        let frame = |cx: &mut TestAppContext| {
            client.update(cx, |state, cx| {
                state.transcript_revision += 1;
                cx.notify();
            });
            cx.run_until_parked();
        };
        frame(cx);
        cx.background_executor
            .advance_clock(Duration::from_millis(60));
        frame(cx);
        assert_eq!(count.read_with(cx, |n, _| *n), 1);
        cx.background_executor
            .advance_clock(Duration::from_millis(50));
        cx.run_until_parked();
        assert_eq!(count.read_with(cx, |n, _| *n), 2);
        frame(cx);
        client.update(cx, |state, cx| {
            state.selected_chat = None;
            cx.notify();
        });
        assert_eq!(count.read_with(cx, |n, _| *n), 3);
        cx.background_executor.advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(count.read_with(cx, |n, _| *n), 3);
    }
}

/// Where a computer's chats are read from and written to: this computer's
/// state, or another computer's [`RemoteComputerSource`]. Sidebar rows, the
/// chat in front and the chat area's own flows take one of these.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ChatSource {
    Local(Entity<AppState>),
    Remote(Entity<RemoteComputerSource>),
}

impl ChatSource {
    /// Its engine client and the data it keeps current.
    pub(crate) fn client(&self, cx: &App) -> Entity<AppState> {
        match self {
            Self::Local(state) => state.clone(),
            Self::Remote(source) => source.read(cx).client.clone(),
        }
    }

    pub(crate) fn read<'a>(&self, cx: &'a App) -> &'a AppState {
        match self {
            Self::Local(state) => state.read(cx),
            Self::Remote(source) => source.read(cx).client.read(cx),
        }
    }

    pub(crate) fn update<R>(
        &self,
        cx: &mut App,
        f: impl FnOnce(&mut AppState, &mut Context<AppState>) -> R,
    ) -> R {
        let client = self.client(cx);
        client.update(cx, f)
    }

    /// Another computer's source; `None` for this computer.
    pub(crate) fn remote(&self) -> Option<&Entity<RemoteComputerSource>> {
        match self {
            Self::Local(_) => None,
            Self::Remote(source) => Some(source),
        }
    }

    /// The chat open on it: this computer's selected chat, or the chat
    /// another computer streams.
    pub(crate) fn open_chat(&self, cx: &App) -> Option<String> {
        match self {
            Self::Local(state) => state.read(cx).selected_chat.clone(),
            Self::Remote(source) => source.read(cx).open.clone(),
        }
    }

    /// Open chat `chat` on it (`None`: none), streaming it on another
    /// computer.
    pub(crate) fn select_chat(&self, chat: Option<String>, cx: &mut App) {
        match self {
            Self::Local(state) => state.update(cx, |state, cx| {
                state.select_chat(chat, cx);
                cx.notify();
            }),
            Self::Remote(source) => source.update(cx, |source, cx| source.open_id(chat, cx)),
        }
    }
}
