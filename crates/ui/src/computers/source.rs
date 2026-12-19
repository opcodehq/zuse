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
use gpui::{App, Context, Entity, EventEmitter, Subscription, Task};
use std::collections::{BTreeMap, HashMap};
use zuse_protocol::{capabilities, methods};

/// A message Send was pressed on in one of this computer's chats while it
/// was offline. It goes once the computer is back, whichever chat is open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HeldMessage {
    pub(crate) text: String,
}

/// A message already shown in one of this cloud computer's chats (its
/// echo, under `message_id`, with the working line) that waits for the
/// computer to be up. The composer hands it here when its chat is left, so
/// it goes whichever chat is in front (see `composer::waiting_send`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WaitingMessage {
    pub(crate) text: String,
    pub(crate) message_id: String,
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
    /// Held messages on their way to the engine.
    sending: HashMap<String, Task<()>>,
    /// Shown messages waiting for this computer to be up, in order, by chat.
    waiting: BTreeMap<String, std::collections::VecDeque<WaitingMessage>>,
    /// The waiting message of a chat on its way to the computer.
    waiting_sending: HashMap<String, Task<()>>,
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
            let streaming = matches!((this.last_revision, revision), (Some(a), Some(b)) if a != b);
            this.last_revision = revision;
            // A chat the client let go (archived, deleted) is no longer open.
            if state.selected_chat.is_none() {
                this.open = None;
            }
            this.release_held(cx);
            this.release_waiting(cx);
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
        Self {
            key,
            last_revision: None,
            sidebar_refresh: None,
            client,
            open: None,
            held: BTreeMap::new(),
            sending: HashMap::new(),
            waiting: BTreeMap::new(),
            waiting_sending: HashMap::new(),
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

    /// Hold `text` for `chat` until this computer is back.
    pub(crate) fn hold(&mut self, chat: String, text: String, cx: &mut Context<Self>) {
        if chat.is_empty() {
            return;
        }
        self.held.insert(chat, HeldMessage { text });
        // A cloud computer asleep comes back only when asked: the user
        // pressing Send asks, so the message goes once it is up.
        if self.client.read(cx).computer_asleep() {
            AppState::wake_computer(self.client.clone(), cx);
        }
        cx.notify();
    }

    /// Keep `messages` (already shown in `chat`) until this computer is up,
    /// then send them in order, whether or not their chat is in front.
    pub(crate) fn wait(
        &mut self,
        chat: String,
        messages: impl IntoIterator<Item = WaitingMessage>,
        cx: &mut Context<Self>,
    ) {
        if chat.is_empty() {
            return;
        }
        self.waiting.entry(chat).or_default().extend(messages);
        if self.client.read(cx).computer_asleep() {
            AppState::wake_computer(self.client.clone(), cx);
        }
        self.release_waiting(cx);
        cx.notify();
    }

    /// The messages waiting for this computer in `chat`.
    pub(crate) fn waiting(&self, chat: &str) -> usize {
        self.waiting.get(chat).map_or(0, |queue| queue.len())
    }

    /// This computer is up: send each chat's first waiting message to the
    /// chat's queue (the server's, for a cloud computer, through
    /// `cloud_delivery`), which its host runs at once when idle. Once it is
    /// taken, the shown copy gives way to the chat's own; a refusal is that
    /// message's failure, as any send's is.
    fn release_waiting(&mut self, cx: &mut Context<Self>) {
        if self.waiting.is_empty() || !self.back(cx) {
            return;
        }
        let Some(engine) = self.engine(cx) else {
            return;
        };
        let ready: Vec<(String, WaitingMessage)> = self
            .waiting
            .iter()
            .filter(|(chat, _)| !self.waiting_sending.contains_key(chat.as_str()))
            .filter_map(|(chat, queue)| queue.front().map(|m| (chat.clone(), m.clone())))
            .collect();
        for (chat, message) in ready {
            let engine = engine.clone();
            let params = serde_json::json!({
                "chatId": chat,
                "text": message.text,
                "attachments": [],
                "holdForTurnEnd": true,
            });
            let task_chat = chat.clone();
            let task = cx.spawn(async move |this, cx| {
                let result = match engine.cloud_target() {
                    Some(target) => {
                        crate::cloud_delivery::send(
                            &target,
                            cx.background_executor(),
                            methods::QUEUE_MESSAGE,
                            params,
                        )
                        .await
                    }
                    None => engine.client().call(methods::QUEUE_MESSAGE, params).await,
                };
                this.update(cx, |this, cx| {
                    this.waiting_sending.remove(&task_chat);
                    if let Some(queue) = this.waiting.get_mut(&task_chat)
                        && queue.front() == Some(&message)
                    {
                        queue.pop_front();
                        if queue.is_empty() {
                            this.waiting.remove(&task_chat);
                        }
                    }
                    let id = message.message_id.clone();
                    let chat_id = task_chat.clone();
                    this.client.update(cx, |client, cx| {
                        client.remove_echo(&chat_id, &id);
                        client.end_pending_send(&chat_id, &id);
                        cx.notify();
                    });
                    if let Err(error) = result {
                        tracing::warn!(%error, "waiting message refused");
                        cx.emit(HeldEvent::Failed {
                            chat: ChatRef::new(this.key.clone(), task_chat.clone()),
                            text: message.text.clone(),
                            error: format!("Send failed: {error}"),
                        });
                    }
                    this.release_waiting(cx);
                    cx.notify();
                })
                .ok();
            });
            self.waiting_sending.insert(chat, task);
        }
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
            let params = serde_json::json!({
                "chatId": chat,
                "text": held.text,
                "attachments": [],
                "holdForTurnEnd": true,
            });
            let task_chat = chat.clone();
            let task = cx.spawn(async move |this, cx| {
                // A cloud computer's queue is the server's: the message goes
                // again under its own id while the computer's runtime
                // restarts or the server deploys (see `cloud_delivery`).
                let result = match engine.cloud_target() {
                    Some(target) => {
                        crate::cloud_delivery::send(
                            &target,
                            cx.background_executor(),
                            methods::QUEUE_MESSAGE,
                            params,
                        )
                        .await
                    }
                    None => engine.client().call(methods::QUEUE_MESSAGE, params).await,
                };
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

    /// A message shown in a cloud chat while its computer came up goes from
    /// the source once the computer is up, whether or not its chat is in
    /// front, and its shown copy gives way to the chat's own. (ZAP-27)
    #[gpui::test]
    fn a_waiting_message_goes_once_its_computer_is_up_whichever_chat_is_open(
        cx: &mut TestAppContext,
    ) {
        struct Queue(std::sync::Mutex<Vec<serde_json::Value>>);
        #[async_trait::async_trait]
        impl zuse_rpc::RpcService for Queue {
            async fn handle(
                &self,
                method: &str,
                params: serde_json::Value,
            ) -> Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
                if method == methods::QUEUE_MESSAGE {
                    self.0.lock().unwrap().push(params);
                    return Ok(zuse_rpc::RpcReply::Value(serde_json::json!({"id": "q1"})));
                }
                Err(zuse_rpc::RpcError::UnknownMethod(method.into()))
            }
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let queue = std::sync::Arc::new(Queue(Default::default()));
        let client = cx.new(|_| {
            let mut state = AppState::new();
            state.selected_chat = Some("other".into());
            state
        });
        let source = cx.new(|cx| RemoteComputerSource::new("peer".into(), client.clone(), cx));
        client.update(cx, |state, _| {
            let echo = state.user_echo("m1", "t0".into(), "yoo".into(), 1);
            state.push_echo("zapper", echo);
            state.begin_pending_send("zapper", "m1", chrono::Utc::now());
        });
        source.update(cx, |source, cx| {
            source.wait(
                "zapper".into(),
                [WaitingMessage {
                    text: "yoo".into(),
                    message_id: "m1".into(),
                }],
                cx,
            )
        });
        assert_eq!(
            source.read_with(cx, |s, _| s.waiting("zapper")),
            1,
            "not up yet"
        );
        assert!(queue.0.lock().unwrap().is_empty());
        // Up, with another chat in front.
        client.update(cx, |state, cx| {
            state.set_test_engine(EngineHandle::from_test_client(zuse_rpc::memory_client(
                queue.clone(),
            )));
            state.connection = crate::state::ConnectionStatus::Ready;
            cx.notify();
        });
        for _ in 0..8 {
            cx.run_until_parked();
            runtime.block_on(async { tokio::task::yield_now().await });
        }
        cx.run_until_parked();
        let sent = queue.0.lock().unwrap().clone();
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(sent[0]["chatId"], "zapper");
        assert_eq!(sent[0]["text"], "yoo");
        assert_eq!(source.read_with(cx, |s, _| s.waiting("zapper")), 0);
        client.read_with(cx, |state, _| {
            assert!(!state.send_pending("zapper", chrono::Utc::now()));
        });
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
