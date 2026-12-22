//! A message to a cloud computer that is not connected (asleep, waking,
//! starting, reconnecting): it reads as sent, the way a local chat's does.
//! It shows in the chat at once with the working line and goes to the server,
//! which wakes the computer for it. Nothing on screen says the computer was
//! away.
use super::*;

impl Composer {
    /// Send the draft without the computer's connection. `false` when this
    /// is no cloud computer, or when the message carries files or notes
    /// (those wait in the draft).
    pub(super) fn send_while_away(&mut self, cx: &mut Context<Self>) -> bool {
        let state = self.state.read(cx);
        if !(state.cloud_computer_coming_up() || state.cloud_wake_failed()) {
            return false;
        }
        let (Some(chat), Some(target)) = (state.selected_chat.clone(), state.cloud_target(cx))
        else {
            return false;
        };
        let text = self.input.read(cx).text().to_owned();
        if chat != self.current_key
            || text.trim().is_empty()
            || !self.staged().is_empty()
            || !self.staged_appshots().is_empty()
            || self.staged_note_count(cx) > 0
        {
            return false;
        }
        let route = Route::Cloud(target);
        // The chat's own settings are read from its computer: until they are
        // known here the message carries none, and the chat's apply.
        let settings = state.selected_chat_row().map(|_| {
            self.pickers
                .read(cx)
                .resolved(cx)
                .settings(crate::settings::current(cx).prompt_suggestions_enabled)
        });
        let message = Submission {
            id: uuid::Uuid::new_v4().to_string(),
            conversation: route.conversation(&chat),
            text: text.clone(),
            files: Vec::new(),
            settings,
            // Behind a turn that still runs, or a message sent before it.
            intent: if self.run_live(cx) {
                Intent::Queue
            } else {
                Intent::Run
            },
            place: Place::default(),
        };
        // It stays until the queue or the transcript lists the message.
        let echo = state.user_echo(
            &message.id,
            "t0".into(),
            text.clone(),
            chrono::Utc::now().timestamp_millis(),
        );
        let first = message.intent == Intent::Run;
        self.state.update(cx, |s, cx| {
            s.push_echo(&chat, echo);
            if first {
                s.begin_pending_send(&chat, &message.id, chrono::Utc::now());
            }
            cx.notify();
        });
        self.input.update(cx, |input, cx| input.set_text("", cx));
        self.failure = None;
        cx.emit(ComposerEvent::Sent {
            chat_id: chat.clone(),
            message_id: message.id.clone(),
        });
        // The server wakes it for the message; this opens the live view.
        crate::state::AppState::wake_computer(self.state.clone(), cx);
        // The chat's own state keeps the shown copy, whichever chat is in
        // front when the answer comes.
        let shown_in = self.state.clone();
        cx.spawn(async move |this, cx| {
            let executor = cx.background_executor().clone();
            let Err(error) = route.send(&executor, &message).await else {
                return;
            };
            tracing::warn!(%chat, message_id = %message.id, %error, "message send failed");
            cx.update(|cx| {
                shown_in.update(cx, |s, cx| {
                    s.remove_echo(&chat, &message.id);
                    s.end_pending_send(&chat, &message.id);
                    cx.notify();
                });
            });
            this.update(cx, |this, cx| {
                let take = DraftTake::detached(text, Vec::new());
                let reason = format!("Send failed: {error}");
                this.return_draft(take, &chat, &[], Some(reason.into()), cx);
            })
            .ok();
        })
        .detach();
        cx.notify();
        true
    }
}
