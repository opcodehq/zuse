//! A cloud computer this app opens as another computer (a cloud Intern's,
//! or one of its threads'), while it is asleep or out of reach.
//!
//! Its transcript and chat rows come from its live watches, which stop
//! while it sleeps. Then its saved history is all there is, and one loader
//! shows it ([`AppState::read_saved_history`]): when its chat is opened or
//! comes to the front with nothing (or only an older copy) on screen, after
//! a fresh start with no local copy, and whenever the account's events say
//! it changed. The server can wake it on its own (a Discord message, a
//! worker's report), run turns, save them and let it sleep again; then the
//! account feed is the only thing that says so. The same feed tells a cloud
//! chat, and the same two answers follow: asleep, show what it saved; woken
//! by itself, connect again. Nothing here wakes a computer (no silent
//! machine cost) or shows a reconnect.
use super::*;
use serde_json::{Value, json};

/// Cloud computers an account event says changed: their saved history (a
/// `conversation` event) or their row (`workspace`). This computer's
/// account feed emits it; the shell hands it to those computers' states
/// ([`AppState::cloud_computer_changed`]), so no computer opens a feed of
/// its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CloudComputersChanged {
    /// The feed opened again or was told to resync: events may have been
    /// missed, so any computer may have changed.
    All,
    /// These computers' workspace ids.
    Named(Vec<String>),
}

impl gpui::EventEmitter<CloudComputersChanged> for AppState {}

impl CloudComputersChanged {
    /// What one account feed frame (its `data`) says, if anything.
    pub(crate) fn of_feed(data: &Value) -> Option<Self> {
        match data["type"].as_str() {
            Some("connected" | "ready" | "reset") => return Some(Self::All),
            Some("revalidate") if data["live"] != false => return Some(Self::All),
            _ => {}
        }
        let mut named: Vec<String> = Vec::new();
        for event in data["events"].as_array().into_iter().flatten() {
            if !matches!(event["kind"].as_str(), Some("conversation" | "workspace")) {
                continue;
            }
            if let Some(workspace) = event["workspaceId"].as_str().filter(|id| !id.is_empty())
                && !named.iter().any(|known| known == workspace)
            {
                named.push(workspace.to_owned());
            }
        }
        (!named.is_empty()).then_some(Self::Named(named))
    }
}

/// An offline cloud computer's saved history, as its state shows it.
#[derive(Default)]
pub(super) struct SavedHistory {
    /// Sessions whose read is in flight; those in `read_again` are read
    /// again once it returns.
    reading: HashSet<String>,
    read_again: HashSet<String>,
    /// The chat in front whose saved history was last read (or tried)
    /// while the computer was offline: opening another one, or this one
    /// again after it was connected, reads it.
    read_for: Option<String>,
    /// Chats opened beside another (an Intern's thread, as a subagent opens)
    /// whose saved history was read.
    beside_read: HashSet<String>,
    /// The last read of the chat in front failed: (chat, reason). Shown
    /// with Try again, never as a blank chat.
    failed: Option<(String, String)>,
    /// Chats whose copy saved on this disk was read (or is being read) to
    /// paint at once, before anything live or fresh arrives.
    cached_read: HashSet<String>,
}

/// Where a session read from saved history shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shown {
    /// The chat in front, as the transcript.
    Front,
    /// A chat opened beside another, with no live watch.
    Beside,
}

/// What to do once a sleeping computer's saved history was read.
enum Next {
    Done,
    /// Another event arrived during the read.
    ReadAgain,
    /// Its row says it woke on its own.
    Reconnect,
}

/// Whether `head` was saved before what `shown` has: the server's copy
/// follows the computer by some seconds, and more when it slept or updated.
fn saved_before(head: &zuse_model::cloud::Head, shown: &[zuse_model::SessionMessageEntry]) -> bool {
    matches!(&head.transcript.frame, zuse_doc::TranscriptFrame::Reset { reset }
        if zuse_model::cloud::precedes_shown(reset, shown))
}

impl AppState {
    /// Whether this state shows a cloud computer from its saved history: a
    /// cloud computer opened as another computer whose connection stopped
    /// or never opened (asleep, or out of reach), with no attempt running.
    pub(crate) fn on_saved_history(&self) -> bool {
        self.boot_attempt.cloud.is_some()
            && matches!(self.connection, ConnectionStatus::Failed(_))
            && self
                .engine
                .as_ref()
                .is_none_or(|engine| engine.connection_stopped())
            && !self.connecting_now()
    }

    /// Where `session` shows from this cloud computer's saved history, if
    /// it does: the chat in front while the computer is offline, or a chat
    /// opened beside another that no live watch feeds.
    fn saved_history_shown(&self, session: &str) -> Option<Shown> {
        if self.selected_chat.as_deref() == Some(session) && self.on_saved_history() {
            return Some(Shown::Front);
        }
        (self.boot_attempt.cloud.is_some()
            && matches!(self.sub_watch_tasks.get(session), Some(None)))
        .then_some(Shown::Beside)
    }

    /// Why the saved history of the chat in front could not be read, while
    /// it is shown from saved history: shown with Try again
    /// ([`Self::retry_saved_history`]).
    pub(crate) fn saved_history_error(&self) -> Option<&str> {
        let (chat, error) = self.boot_attempt.saved.failed.as_ref()?;
        (self.on_saved_history() && self.selected_chat.as_deref() == Some(chat.as_str()))
            .then_some(error.as_str())
    }

    /// A chat that needs its saved history read: the chat in front of an
    /// offline cloud computer opened (or brought to the front) since the
    /// last read, after a fresh start with no local copy, or after the
    /// computer went offline; or a chat opened beside another that nothing
    /// live feeds. The shell asks this whenever the computer's state
    /// changes.
    pub(crate) fn saved_history_wanted(&self) -> Option<String> {
        let saved = &self.boot_attempt.saved;
        if let Some(chat) = self.selected_chat.as_ref()
            && self.on_saved_history()
            && saved.read_for.as_ref() != Some(chat)
            && !saved.reading.contains(chat)
        {
            return Some(chat.clone());
        }
        if self.boot_attempt.cloud.is_none() {
            return None;
        }
        self.sub_watch_tasks
            .iter()
            .filter(|(_, task)| task.is_none())
            .map(|(doc, _)| doc)
            .find(|doc| !saved.beside_read.contains(*doc) && !saved.reading.contains(*doc))
            .cloned()
    }

    /// Read every chat that needs its saved history
    /// ([`Self::saved_history_wanted`]). Once connected, its live watches
    /// show the chat in front; a later sleep reads what was saved since.
    pub(crate) fn show_saved_history_if_wanted(state: Entity<Self>, cx: &mut App) {
        Self::paint_cached_history(state.clone(), cx);
        // Each read marks its chat read; the bound only guards a chat that
        // could not start one.
        for _ in 0..16 {
            let Some(session) = state.read(cx).saved_history_wanted() else {
                break;
            };
            Self::read_saved(state.clone(), session, cx);
        }
        let s = state.read(cx);
        let live = s.connection == ConnectionStatus::Ready
            && s.engine
                .as_ref()
                .is_some_and(|engine| !engine.connection_stopped());
        if live && s.boot_attempt.saved.read_for.is_some() {
            state.update(cx, |s, _| {
                s.boot_attempt.saved.read_for = None;
                s.boot_attempt.saved.failed = None;
            });
        }
        // A chat beside another that closed is read afresh if it opens
        // again.
        if state
            .read(cx)
            .boot_attempt
            .saved
            .beside_read
            .iter()
            .any(|doc| !state.read(cx).sub_watch_tasks.contains_key(doc))
        {
            state.update(cx, |s, _| {
                let open = &s.sub_watch_tasks;
                s.boot_attempt
                    .saved
                    .beside_read
                    .retain(|doc| open.contains_key(doc));
            });
        }
    }

    /// Paint the chat in front from the copy this disk saved, the way a
    /// regular cloud chat opens (`CloudHistory` with `cacheOnly`: the
    /// engine decrypts the page it saved for this account, never asking the
    /// server or the computer). It runs as soon as the chat is opened, while
    /// the computer is still connecting, asleep or waking, so a cloud Intern
    /// opened after a restart shows its history at once instead of a blank
    /// chat or a loader. Once per chat; anything live or fresh replaces it.
    fn paint_cached_history(state: Entity<Self>, cx: &mut App) {
        let s = state.read(cx);
        let Some(chat) = s.selected_chat.clone() else {
            return;
        };
        let live = s.engine.as_ref().is_some_and(|e| !e.connection_stopped())
            && s.connection == ConnectionStatus::Ready
            && s.transcript_replayed;
        if s.boot_attempt.cloud.is_none()
            || live
            || !s.transcript.is_empty()
            || s.boot_attempt.saved.cached_read.contains(&chat)
        {
            return;
        }
        let Some(RemoteTarget::Cloud(target)) = s
            .boot_attempt
            .cloud
            .as_ref()
            .and_then(|config| config.target.clone())
        else {
            return;
        };
        let controller = target.controller.clone();
        let params = json!({
            "workspaceId": target.workspace,
            "sessionId": chat,
            "cacheOnly": true,
            "expectedAccountId": target.subject,
            "expectedOrganizationId": target.organization,
        });
        state.update(cx, |s, _| {
            s.boot_attempt.saved.cached_read.insert(chat.clone());
        });
        let state = state.downgrade();
        let switched = crate::computers::switch_settled(cx);
        cx.spawn(async move |cx| {
            switched.await;
            let result = controller
                .client()
                .call_scoped(methods::CLOUD_HISTORY, params)
                .await;
            let Some(state) = state.upgrade() else {
                return;
            };
            state.update(cx, |s, cx| {
                let Ok(value) = result else {
                    return;
                };
                if value["provisional"] != true
                    || value["accountId"] != target.subject
                    || value["organizationId"].as_str() != target.organization.as_deref()
                    || s.selected_chat.as_deref() != Some(chat.as_str())
                    || !s.transcript.is_empty()
                {
                    return;
                }
                let Ok(head) =
                    serde_json::from_value::<zuse_model::cloud::Head>(value["head"].clone())
                else {
                    return;
                };
                if head.workspace_id != target.workspace || head.session_id != chat {
                    return;
                }
                s.show_saved_history(head, cx);
                if !s.transcript.is_empty() {
                    s.transcript_replayed = true;
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Try again after a failed read of the chat in front's saved history.
    pub(crate) fn retry_saved_history(state: Entity<Self>, cx: &mut App) {
        state.update(cx, |s, cx| {
            s.boot_attempt.saved.failed = None;
            cx.notify();
        });
        Self::read_saved_history(state, cx);
    }

    /// The chat in front's saved history, read now (see [`Self::read_saved`]).
    pub(crate) fn read_saved_history(state: Entity<Self>, cx: &mut App) {
        let s = state.read(cx);
        let Some(session) = s.selected_chat.clone().or_else(|| {
            match s.boot_attempt.cloud.as_ref()?.target.as_ref()? {
                RemoteTarget::Cloud(target) => Some(target.initial_session.clone()),
                _ => None,
            }
        }) else {
            return;
        };
        Self::read_saved(state, session, cx);
    }

    /// An account event named this cloud computer: its saved history or its
    /// row changed. Every chat it shows from saved history is read again; a
    /// connected computer's live watches already carry the change, and one
    /// being opened or woken reads it once attached.
    pub(crate) fn cloud_computer_changed(state: Entity<Self>, cx: &mut App) {
        let beside: Vec<String> = state
            .read(cx)
            .sub_watch_tasks
            .iter()
            .filter(|(_, task)| task.is_none())
            .map(|(doc, _)| doc.clone())
            .collect();
        Self::read_saved_history(state.clone(), cx);
        for doc in beside {
            Self::read_saved(state.clone(), doc, cx);
        }
    }

    /// The one loader for "show a sleeping (or unreachable) cloud chat's
    /// saved history", whether it is the chat in front or one opened beside
    /// it (an Intern's thread). It reads it with `CloudHistory`, which never
    /// resumes the computer, and shows it in the same transcript views as a
    /// live chat. While the read runs, a chat in front with nothing on
    /// screen shows the transcript's loading state; a read that fails says
    /// so with Try again. If the computer's row says it woke on its own
    /// ([`woke_on_its_own`]), it is connected again the way Retry does,
    /// never woken; its live watches then replace what was shown.
    fn read_saved(state: Entity<Self>, session: String, cx: &mut App) {
        let s = state.read(cx);
        if s.saved_history_shown(&session).is_none() {
            return;
        }
        if s.boot_attempt.saved.reading.contains(&session) {
            state.update(cx, |s, _| {
                s.boot_attempt.saved.read_again.insert(session);
            });
            return;
        }
        let Some(RemoteTarget::Cloud(target)) = s
            .boot_attempt
            .cloud
            .as_ref()
            .and_then(|config| config.target.clone())
        else {
            return;
        };
        let controller = target.controller.clone();
        let params = json!({
            "workspaceId": target.workspace,
            "sessionId": session,
            "expectedAccountId": target.subject,
            "expectedOrganizationId": target.organization,
            "incremental": true,
        });
        state.update(cx, |s, cx| {
            let saved = &mut s.boot_attempt.saved;
            saved.reading.insert(session.clone());
            if s.selected_chat.as_deref() == Some(session.as_str()) {
                saved.read_for = Some(session.clone());
                // Nothing of this chat on screen yet: the transcript's
                // loading state, never a blank chat.
                if s.transcript.is_empty() {
                    s.transcript_replayed = false;
                    cx.notify();
                }
            } else {
                saved.beside_read.insert(session.clone());
            }
        });
        let state = state.downgrade();
        let switched = crate::computers::switch_settled(cx);
        cx.spawn(async move |cx| {
            switched.await;
            let result = controller
                .client()
                .call_scoped(methods::CLOUD_HISTORY, params)
                .await;
            let Some(state) = state.upgrade() else {
                return;
            };
            let next = state.update(cx, |s, cx| {
                let next = s.saved_history_read(&target, &session, result, cx);
                cx.notify();
                next
            });
            cx.update(|cx| match next {
                Next::Done => {}
                Next::ReadAgain => Self::read_saved(state, session, cx),
                Next::Reconnect => Self::reconnect_quietly(state, cx),
            });
        })
        .detach();
    }

    fn saved_history_read(
        &mut self,
        target: &CloudTarget,
        session: &str,
        result: Result<Value, RpcError>,
        cx: &mut Context<Self>,
    ) -> Next {
        self.boot_attempt.saved.reading.remove(session);
        let next = if self.boot_attempt.saved.read_again.remove(session) {
            Next::ReadAgain
        } else {
            Next::Done
        };
        // Connected (or being opened) meanwhile, or closed: nothing to show.
        let Some(shown) = self.saved_history_shown(session) else {
            return Next::Done;
        };
        let front = shown == Shown::Front;
        let value = match result {
            Ok(value)
                if value["accountId"] == target.subject
                    && value["organizationId"].as_str() == target.organization.as_deref() =>
            {
                value
            }
            // Another account's answer: nothing to show from it.
            Ok(_) => {
                if front {
                    self.transcript_replayed = true;
                }
                return Next::Done;
            }
            // Nothing saved yet: an empty chat, not a failure.
            Err(error) if crate::cloud_history::not_saved_yet(&error) => {
                if front {
                    self.boot_attempt.saved.failed = None;
                    self.transcript_replayed = true;
                }
                return next;
            }
            Err(error) => {
                tracing::info!(workspace = %target.workspace, %error,
                    "offline cloud computer: saved history not read");
                if front {
                    self.boot_attempt.saved.failed = Some((
                        session.to_owned(),
                        crate::cloud_history::history_error_text(&error),
                    ));
                    self.transcript_replayed = true;
                }
                // A chat beside another stays marked read after a failed
                // read: unmarking it made every state change (this read's
                // own notify included) read it again at once, a loop that
                // never settled. It is read afresh when it opens again
                // (`show_saved_history_if_wanted` forgets closed ones), and a
                // live watch replaces it once its computer connects.
                return next;
            }
        };
        let head = match serde_json::from_value::<zuse_model::cloud::Head>(value["head"].clone()) {
            Ok(head) => head,
            Err(error) => {
                tracing::info!(%error, "offline cloud computer: saved history unreadable");
                if front {
                    self.transcript_replayed = true;
                }
                return next;
            }
        };
        if front {
            self.boot_attempt.saved.failed = None;
            self.show_saved_history(head, cx);
            self.transcript_replayed = true;
            if self.computer_asleep()
                && woke_on_its_own(Lifecycle::of_row(&value["workspace"]), true)
            {
                return Next::Reconnect;
            }
        } else {
            self.show_saved_beside(session, head);
        }
        next
    }

    /// Show what an offline computer saved as its own: the conversations it
    /// lists (their previews too) and, for the chat in front, its
    /// transcript. Its live watches replace both once it is connected: their
    /// opening frame resets the transcript, so nothing shows twice.
    /// A copy from before what is on screen shows nothing.
    fn show_saved_history(&mut self, head: zuse_model::cloud::Head, cx: &mut Context<Self>) {
        if self.selected_chat.as_deref() == Some(head.session_id.as_str())
            && saved_before(&head, &self.transcript)
        {
            return;
        }
        let mut chats = self.chats.clone();
        for chat in head.conversations.iter().chain(std::iter::once(&head.chat)) {
            chats.retain(|known| known.id != chat.id);
            chats.push(chat.clone());
        }
        self.apply_chats(chats);
        if self.selected_chat.as_deref() == Some(head.session_id.as_str()) {
            let _ = self.receive_transcript_update(head.transcript, cx);
        }
    }

    /// Show a chat opened beside another (an Intern's thread) as it was
    /// saved, in the same subagent transcript view a live one fills. A live
    /// watch, once one attaches, replaces it.
    fn show_saved_beside(&mut self, doc: &str, head: zuse_model::cloud::Head) {
        if saved_before(&head, self.sub_transcript(doc)) {
            return;
        }
        let zuse_doc::TranscriptFrame::Reset { reset } = head.transcript.frame else {
            return;
        };
        let entries = reset.to_vec();
        self.prepared_transcripts.remove(doc);
        self.transcript_revision = self.transcript_revision.wrapping_add(1);
        self.transcript_baselines.insert(
            doc.to_owned(),
            Arc::new(zuse_doc::TranscriptBaseline::capture(&entries)),
        );
        self.sub_transcripts.insert(doc.to_owned(), entries);
    }

    /// The computer woke on its own: open its connection again, as Retry
    /// does, without resuming it. It keeps showing as it was (asleep, with
    /// its saved history) until attached, and an attempt that fails leaves
    /// it so, with no wake error, since nobody asked.
    fn reconnect_quietly(state: Entity<Self>, cx: &mut App) {
        let s = state.read(cx);
        if !s.computer_asleep() || s.connecting_now() {
            return;
        }
        Self::retry_computer(state.clone(), cx);
        state.update(cx, |s, _| {
            if s.boot_attempt.in_flight.is_some() {
                s.boot_attempt.quiet = true;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Saved history and row changes name their computer; a feed that
    /// (re)opened or resynced may have missed some, so it names them all.
    /// Other kinds name none.
    #[test]
    fn conversation_and_workspace_events_name_their_computer() {
        let events = json!({"type":"events","events":[
            {"kind":"conversation","resourceId":"s-1","workspaceId":"seo-computer",
                "payload":{"messageCount":4,"lastMessageStatus":"complete"}},
            {"kind":"workspace","resourceId":"thread-computer","workspaceId":"thread-computer"},
            {"kind":"conversation","resourceId":"s-2","workspaceId":"seo-computer"},
            {"kind":"billing","resourceId":"plan"},
            {"kind":"environment","resourceId":"project"},
        ]});
        assert_eq!(
            CloudComputersChanged::of_feed(&events),
            Some(CloudComputersChanged::Named(vec![
                "seo-computer".into(),
                "thread-computer".into()
            ]))
        );
        for resync in [
            json!({"type":"connected"}),
            json!({"type":"reset"}),
            json!({"type":"revalidate"}),
        ] {
            assert_eq!(
                CloudComputersChanged::of_feed(&resync),
                Some(CloudComputersChanged::All),
                "{resync}"
            );
        }
        for nothing in [
            json!({"type":"revalidate","live":false}),
            json!({"type":"error","status":503}),
            json!({"type":"events","events":[{"kind":"billing","resourceId":"plan"}]}),
        ] {
            assert_eq!(CloudComputersChanged::of_feed(&nothing), None, "{nothing}");
        }
    }
}
