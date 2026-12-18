//! A cloud computer this app opens as another computer (a cloud Zapper's,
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
    /// A read is in flight; read again once it returns when `read_again`.
    reading: bool,
    read_again: bool,
    /// The chat whose saved history was last read (or tried) while the
    /// computer was offline: opening another one, or this one again after
    /// it was connected, reads it.
    read_for: Option<String>,
    /// The last read of the chat in front failed: (chat, reason). Shown
    /// with Try again, never as a blank chat.
    failed: Option<(String, String)>,
}

/// What to do once a sleeping computer's saved history was read.
enum Next {
    Done,
    /// Another event arrived during the read.
    ReadAgain,
    /// Its row says it woke on its own.
    Reconnect,
}

impl AppState {
    /// Whether this state shows a cloud computer from its saved history: a
    /// cloud computer opened as another computer whose connection stopped
    /// or never opened (asleep, or out of reach), with no attempt running.
    fn on_saved_history(&self) -> bool {
        self.boot_attempt.cloud.is_some()
            && matches!(self.connection, ConnectionStatus::Failed(_))
            && self
                .engine
                .as_ref()
                .is_none_or(|engine| engine.connection_stopped())
            && !self.connecting_now()
    }

    /// Why the saved history of the chat in front could not be read, while
    /// it is shown from saved history: shown with Try again
    /// ([`Self::retry_saved_history`]).
    pub(crate) fn saved_history_error(&self) -> Option<&str> {
        let (chat, error) = self.boot_attempt.saved.failed.as_ref()?;
        (self.on_saved_history() && self.selected_chat.as_deref() == Some(chat.as_str()))
            .then_some(error.as_str())
    }

    /// The chat in front of an offline cloud computer needs its saved
    /// history: it was opened (or came to the front) since the last read,
    /// after a fresh start with no local copy, or after the computer went
    /// offline. The shell asks this whenever the computer's state changes.
    pub(crate) fn saved_history_wanted(&self) -> bool {
        self.on_saved_history()
            && !self.boot_attempt.saved.reading
            && self.selected_chat.is_some()
            && self.boot_attempt.saved.read_for != self.selected_chat
    }

    /// Read the chat in front's saved history if it needs it
    /// ([`Self::saved_history_wanted`]).
    /// Once connected, its live watches show the chat; a later sleep reads
    /// what was saved since.
    pub(crate) fn show_saved_history_if_wanted(state: Entity<Self>, cx: &mut App) {
        let s = state.read(cx);
        if s.saved_history_wanted() {
            return Self::read_saved_history(state, cx);
        }
        let live = s.connection == ConnectionStatus::Ready
            && s.engine
                .as_ref()
                .is_some_and(|engine| !engine.connection_stopped());
        if live && s.boot_attempt.saved.read_for.is_some() {
            state.update(cx, |s, _| s.boot_attempt.saved = SavedHistory::default());
        }
    }

    /// Try again after a failed read of the chat in front's saved history.
    pub(crate) fn retry_saved_history(state: Entity<Self>, cx: &mut App) {
        state.update(cx, |s, cx| {
            s.boot_attempt.saved.failed = None;
            cx.notify();
        });
        Self::read_saved_history(state, cx);
    }

    /// An account event named this cloud computer: its saved history or its
    /// row changed. A connected computer's live watches already carry the
    /// change, and one being opened or woken reads it once attached.
    pub(crate) fn cloud_computer_changed(state: Entity<Self>, cx: &mut App) {
        Self::read_saved_history(state, cx);
    }

    /// The one loader for "show a sleeping (or unreachable) cloud chat's
    /// saved history". It reads it with `CloudHistory`, which never resumes
    /// the computer, and shows it as that computer's own transcript and chat
    /// rows, in the same views as a live chat. While the read runs, a chat
    /// with nothing on screen shows the transcript's loading state; a read
    /// that fails says so with Try again. If the computer's row says it woke
    /// on its own ([`woke_on_its_own`]), it is connected again the way Retry
    /// does, never woken; its live watches then replace what was shown.
    pub(crate) fn read_saved_history(state: Entity<Self>, cx: &mut App) {
        let s = state.read(cx);
        if !s.on_saved_history() {
            return;
        }
        if s.boot_attempt.saved.reading {
            state.update(cx, |s, _| s.boot_attempt.saved.read_again = true);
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
        let session = s
            .selected_chat
            .clone()
            .unwrap_or_else(|| target.initial_session.clone());
        // Through this computer's current controller, as Wake and Retry go.
        let controller =
            crate::computers::local_engine(cx).unwrap_or_else(|| target.controller.clone());
        let params = json!({
            "workspaceId": target.workspace,
            "sessionId": session,
            "expectedAccountId": target.subject,
            "expectedOrganizationId": target.organization,
            "incremental": true,
        });
        state.update(cx, |s, cx| {
            s.boot_attempt.saved.reading = true;
            s.boot_attempt.saved.read_for = s.selected_chat.clone();
            // Nothing of this chat on screen yet: the transcript's loading
            // state, never a blank chat.
            if s.selected_chat.as_deref() == Some(session.as_str()) && s.transcript.is_empty() {
                s.transcript_replayed = false;
                cx.notify();
            }
        });
        let state = state.downgrade();
        cx.spawn(async move |cx| {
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
                Next::ReadAgain => Self::read_saved_history(state, cx),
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
        self.boot_attempt.saved.reading = false;
        let next = if std::mem::take(&mut self.boot_attempt.saved.read_again) {
            Next::ReadAgain
        } else {
            Next::Done
        };
        // Connected (or being opened) meanwhile: its live watches carry it.
        if !self.on_saved_history() {
            return Next::Done;
        }
        let in_front = self.selected_chat.as_deref() == Some(session);
        let value = match result {
            Ok(value)
                if value["accountId"] == target.subject
                    && value["organizationId"].as_str() == target.organization.as_deref() =>
            {
                value
            }
            // Another account's answer: nothing to show from it.
            Ok(_) => {
                if in_front {
                    self.transcript_replayed = true;
                }
                return Next::Done;
            }
            // Nothing saved yet: an empty chat, not a failure.
            Err(error) if crate::cloud_history::not_saved_yet(&error) => {
                if in_front {
                    self.boot_attempt.saved.failed = None;
                    self.transcript_replayed = true;
                }
                return next;
            }
            Err(error) => {
                tracing::info!(workspace = %target.workspace, %error,
                    "offline cloud computer: saved history not read");
                if in_front {
                    self.boot_attempt.saved.failed = Some((
                        session.to_owned(),
                        crate::cloud_history::history_error_text(&error),
                    ));
                    self.transcript_replayed = true;
                }
                return next;
            }
        };
        if in_front {
            self.boot_attempt.saved.failed = None;
        }
        self.show_saved_history(&value["head"], cx);
        if in_front {
            self.transcript_replayed = true;
        }
        if self.computer_asleep() && woke_on_its_own(Lifecycle::of_row(&value["workspace"]), true) {
            return Next::Reconnect;
        }
        next
    }

    /// Show what an offline computer saved as its own: the conversations it
    /// lists (their previews too) and, for the chat in front, its
    /// transcript. Its live watches replace both once it is connected: their
    /// opening frame resets the transcript, so nothing shows twice.
    fn show_saved_history(&mut self, head: &Value, cx: &mut Context<Self>) {
        let head = match serde_json::from_value::<zuse_model::cloud::Head>(head.clone()) {
            Ok(head) => head,
            Err(error) => {
                tracing::info!(%error, "offline cloud computer: saved history unreadable");
                return;
            }
        };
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
