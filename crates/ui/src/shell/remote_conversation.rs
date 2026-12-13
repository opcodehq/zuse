//! Another computer's chat in the window's one chat area, put in front the
//! way a cloud conversation is.
//!
//! The window has one state, this computer's (`ChatSurface::local_state`),
//! and it never changes. Another computer is a data source: its connection
//! and engine client, the cached chat list its sidebar rows are drawn from,
//! and the transcript stream of its chat that is open. Opening one of its
//! chats puts a [`RemoteConversation`] in front of the chat area (like
//! `Front::Cloud`): the conversation's transcript, composer and terminals
//! are its own, fed by and talking to that computer's engine, and this
//! computer's composer, transcript and terminals stay where they are.
//!
//! Each other computer keeps its remote conversation while it is listed, so
//! its chats' drafts (keyed by chat id in its composer, so by `ChatRef`) wait
//! for the user to come back. Messages held while the computer is offline are
//! kept by its source, per `ChatRef`, and go when it is back even if the user
//! has left the chat. Only the conversation in front streams a transcript:
//! leaving it stops that computer's stream.
use super::*;
use crate::computers::{ChatSource, RemoteComputerSource};

/// One other computer's conversation views and the data source they read.
pub(crate) struct RemoteConversation {
    /// Its computer's data source: the engine client (with its routes,
    /// health and identity checks), the chat list, the stream of the chat
    /// open in this conversation and the messages held for the computer.
    pub(super) source: Entity<RemoteComputerSource>,
    pub(super) views: ConversationViews,
}

impl RemoteConversation {
    fn new(source: Entity<RemoteComputerSource>, cx: &mut Context<ChatSurface>) -> Self {
        let client = source.read(cx).client().clone();
        let views = ConversationViews::new(&client, cx);
        views.composer.update(cx, |composer, cx| {
            composer.hold_sends_in(source.clone(), cx);
        });
        Self { source, views }
    }
}

impl ChatArea {
    /// The remote conversation in front, with its computer's key.
    pub(super) fn remote_front(&self) -> Option<(&str, &RemoteConversation)> {
        let key = self.front.remote()?;
        self.remote.get(key).map(|remote| (key, remote))
    }

    fn remote_front_mut(&mut self) -> Option<&mut RemoteConversation> {
        let key = self.front.remote()?.to_owned();
        self.remote.get_mut(&key)
    }

    /// The composer in front: the remote conversation's, else this computer's.
    pub(super) fn composer(&self) -> &Entity<Composer> {
        self.remote_front()
            .map(|(_, remote)| &remote.views.composer)
            .unwrap_or(&self.own_composer)
    }

    /// The transcript view in front: the remote conversation's, else this
    /// computer's.
    pub(super) fn transcript(&self) -> &Entity<Transcript> {
        self.remote_front()
            .map(|(_, remote)| &remote.views.transcript)
            .unwrap_or(&self.own_transcript)
    }

    /// The bottom terminal of the conversation in front; another computer's
    /// runs on that computer.
    pub(super) fn terminal(&self) -> Option<&Entity<TerminalPanel>> {
        match self.remote_front() {
            Some((_, remote)) => remote.views.terminal.as_ref(),
            None => self.own_terminal.as_ref(),
        }
    }

    pub(super) fn terminal_slot(&mut self) -> &mut Option<Entity<TerminalPanel>> {
        if self
            .front
            .remote()
            .is_some_and(|key| self.remote.contains_key(key))
        {
            return &mut self
                .remote_front_mut()
                .expect("checked above")
                .views
                .terminal;
        }
        &mut self.own_terminal
    }

    /// The right pane's terminal host of the conversation in front.
    pub(super) fn right_terminal(&self) -> Option<&Entity<TerminalPanel>> {
        match self.remote_front() {
            Some((_, remote)) => remote.views.right_terminal.as_ref(),
            None => self.own_right_terminal.as_ref(),
        }
    }

    pub(super) fn right_terminal_slot(&mut self) -> &mut Option<Entity<TerminalPanel>> {
        if self
            .front
            .remote()
            .is_some_and(|key| self.remote.contains_key(key))
        {
            return &mut self
                .remote_front_mut()
                .expect("checked above")
                .views
                .right_terminal;
        }
        &mut self.own_right_terminal
    }
}

impl ChatSurface {
    /// Where the chat in front is read from and written to: the remote
    /// conversation's computer, else this computer's state. The window's own
    /// state is `local_state`; it never changes.
    pub(super) fn source(&self) -> ChatSource {
        self.chat
            .remote_front()
            .map(|(_, remote)| ChatSource::Remote(remote.source.clone()))
            .unwrap_or_else(|| ChatSource::Local(self.local_state.clone()))
    }

    /// The source of the computer `key` names, as the chat area knows it:
    /// this computer's state, or the source of another computer whose
    /// conversation it holds. Flows that started on one computer (a new
    /// thread tab, a side chat, a handoff) finish there through this, even
    /// if another computer's chat came in front meanwhile.
    pub(super) fn source_for(&self, key: &str) -> Option<ChatSource> {
        if key == crate::computers::LOCAL {
            return Some(ChatSource::Local(self.local_state.clone()));
        }
        self.chat
            .remote
            .get(key)
            .map(|remote| ChatSource::Remote(remote.source.clone()))
    }

    /// Chat `chat` on the computer in front.
    pub(super) fn chat_ref(&self, chat: &str) -> crate::computers::ChatRef {
        crate::computers::ChatRef::new(self.computer_key(), chat)
    }

    /// The chat in front with its computer, if a chat (not the canvas or a
    /// cloud conversation) is in front.
    pub(super) fn front_chat_ref(&self, cx: &App) -> Option<crate::computers::ChatRef> {
        if self.chat.front.cloud().is_some() {
            return None;
        }
        let chat = self.source().open_chat(cx)?;
        Some(crate::computers::ChatRef::new(self.computer_key(), chat))
    }

    /// The key of the computer whose chat (or new-chat canvas) is in front
    /// ([`crate::computers::LOCAL`] for this one).
    pub(super) fn computer_key(&self) -> String {
        self.chat
            .remote_front()
            .map(|(key, _)| key.to_owned())
            .unwrap_or_else(|| crate::computers::LOCAL.to_owned())
    }

    /// Put another computer's conversation (`key`, read through `source`)
    /// in front, built the first time. The conversation that leaves stops
    /// streaming its chat; this computer's own selection is cleared, so only
    /// one chat is ever in front. Nothing of this computer's is swapped out.
    pub(super) fn show_remote(
        &mut self,
        key: String,
        source: Entity<RemoteComputerSource>,
        cx: &mut Context<Self>,
    ) {
        if self.chat.front.remote() == Some(key.as_str())
            && self
                .chat
                .remote
                .get(&key)
                .is_some_and(|r| r.source == source)
        {
            return;
        }
        self.leave_front_source(cx);
        let client = source.read(cx).client().clone();
        if self
            .chat
            .remote
            .get(&key)
            .is_none_or(|r| r.source != source)
        {
            let remote = RemoteConversation::new(source, cx);
            self.chat.remote.insert(key.clone(), remote);
        }
        // GPUI's `cx.observe` activates observers via `cx.defer`, so views must
        // subscribe before `set_sidebar_only(false)` notifies `client`.
        client.update(cx, |state, cx| state.set_sidebar_only(false, cx));
        self.chat.front = front_conversation::FrontConversation::remote_conversation(key);
        self.chat.active_chat.clear();
        cx.notify();
    }

    /// Bring this computer's own conversation back in front (cloud chats,
    /// the launch view, this computer's chats and new chats).
    pub(super) fn show_local(&mut self, cx: &mut Context<Self>) {
        if self.chat.front.remote().is_none() {
            return;
        }
        self.leave_front_source(cx);
        self.chat.front = front_conversation::FrontConversation::default();
        self.chat.active_chat.clear();
        cx.notify();
    }

    /// The chat in front stops: its computer's stream ends (another
    /// computer) or this computer's selection clears.
    fn leave_front_source(&mut self, cx: &mut Context<Self>) {
        let source = self.source();
        self.select_front_chat(None, cx);
        if source.remote().is_some() {
            source.update(cx, |state, cx| state.set_sidebar_only(true, cx));
        }
    }

    /// A computer was removed: its conversation goes, and if it was in
    /// front, this computer's canvas takes its place.
    pub(super) fn forget_computer(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.chat.front.remote() == Some(key) {
            self.show_local(cx);
        }
        self.chat.remote.remove(key);
    }

    /// A computer turned out to be another one already listed: its
    /// conversation (drafts included) moves to the kept key, and its held
    /// messages to the kept computer's source (`kept`).
    pub(super) fn rekey_computer(
        &mut self,
        from: &str,
        to: &str,
        kept: Option<Entity<RemoteComputerSource>>,
        cx: &mut Context<Self>,
    ) {
        let Some(remote) = self.chat.remote.remove(from) else {
            return;
        };
        if let Some(kept) = kept.filter(|kept| *kept != remote.source) {
            let held: Vec<(String, String)> = {
                let source = remote.source.read(cx);
                source
                    .held_chats()
                    .filter_map(|chat| {
                        let text = source.held(&chat.chat)?.text.clone();
                        Some((chat.chat, text))
                    })
                    .collect()
            };
            kept.update(cx, |kept, cx| {
                for (chat, text) in held {
                    if kept.held(&chat).is_none() {
                        kept.hold(chat, text, cx);
                    }
                }
            });
        } else {
            remote
                .source
                .update(cx, |source, _| source.rekey(to.to_owned()));
        }
        let front = self.chat.front.remote() == Some(from);
        self.chat.remote.entry(to.to_owned()).or_insert(remote);
        if front {
            self.chat.front.set_remote(to.to_owned());
            self.source()
                .update(cx, |state, cx| state.set_sidebar_only(false, cx));
        }
        cx.notify();
    }

    /// Every composer the chat area holds with its computer: this
    /// computer's and each other computer's remote conversation's.
    pub(super) fn computer_composers(&self) -> Vec<(String, Entity<Composer>)> {
        std::iter::once((
            crate::computers::LOCAL.to_owned(),
            self.chat.own_composer.clone(),
        ))
        .chain(
            self.chat
                .remote
                .iter()
                .map(|(key, remote)| (key.clone(), remote.views.composer.clone())),
        )
        .collect()
    }
}
