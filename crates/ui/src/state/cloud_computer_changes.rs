//! A cloud computer this app opens as another computer (a cloud Zapper's,
//! or one of its threads'), told by the account's events that it changed.
//!
//! Its transcript and chat rows come from its live watches, which stop
//! while it sleeps. The server can wake it on its own (a Discord message, a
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

/// What to do once a sleeping computer's saved history was read.
enum Next {
    Done,
    /// Another event arrived during the read.
    ReadAgain,
    /// Its row says it woke on its own.
    Reconnect,
}

impl AppState {
    /// An account event named this cloud computer: its saved history or its
    /// row changed. A connected computer's live watches already carry the
    /// change, and one being opened or woken reads it once attached. An
    /// asleep one has its saved history read (`CloudHistory`, which never
    /// resumes it): still asleep, that history is shown as its transcript
    /// and chat rows; up again on its own ([`woke_on_its_own`]), it is
    /// connected again the way Retry does, never woken.
    pub(crate) fn cloud_computer_changed(state: Entity<Self>, cx: &mut App) {
        let s = state.read(cx);
        if !s.computer_asleep() || s.connecting_now() {
            return;
        }
        if s.boot_attempt.saved_read {
            state.update(cx, |s, _| s.boot_attempt.read_again = true);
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
        state.update(cx, |s, _| s.boot_attempt.saved_read = true);
        let state = state.downgrade();
        cx.spawn(async move |cx| {
            let result = controller
                .client()
                .call_scoped(methods::CLOUD_HISTORY, params)
                .await;
            let Some(state) = state.upgrade() else {
                return;
            };
            let next = state.update(cx, |s, cx| s.saved_history_read(&target, result, cx));
            cx.update(|cx| match next {
                Next::Done => {}
                Next::ReadAgain => Self::cloud_computer_changed(state, cx),
                Next::Reconnect => Self::reconnect_quietly(state, cx),
            });
        })
        .detach();
    }

    fn saved_history_read(
        &mut self,
        target: &CloudTarget,
        result: Result<Value, RpcError>,
        cx: &mut Context<Self>,
    ) -> Next {
        self.boot_attempt.saved_read = false;
        let next = if std::mem::take(&mut self.boot_attempt.read_again) {
            Next::ReadAgain
        } else {
            Next::Done
        };
        // Connected (or being opened) meanwhile: its live watches carry it.
        if !self.computer_asleep() || self.connecting_now() {
            return Next::Done;
        }
        let value = match result {
            Ok(value)
                if value["accountId"] == target.subject
                    && value["organizationId"].as_str() == target.organization.as_deref() =>
            {
                value
            }
            Ok(_) => return Next::Done,
            Err(error) => {
                tracing::info!(workspace = %target.workspace, %error,
                    "asleep cloud computer: saved history not read");
                return next;
            }
        };
        if woke_on_its_own(Lifecycle::of_row(&value["workspace"]), true) {
            return Next::Reconnect;
        }
        self.show_saved_history(&value["head"], cx);
        next
    }

    /// Show what a sleeping computer saved as its own: the conversations it
    /// lists (their previews too) and, for the chat in front, its
    /// transcript. Its live watches replace both once it is connected.
    fn show_saved_history(&mut self, head: &Value, cx: &mut Context<Self>) {
        let head = match serde_json::from_value::<zuse_model::cloud::Head>(head.clone()) {
            Ok(head) => head,
            Err(error) => {
                tracing::info!(%error, "asleep cloud computer: saved history unreadable");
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
        cx.notify();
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
