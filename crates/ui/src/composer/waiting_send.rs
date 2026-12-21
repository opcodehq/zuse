//! A message sent to a cloud computer that is coming up (asleep, waking,
//! starting): it reads as sent, the way a local chat's message does. It
//! shows in the chat at once with the Intern's working line, the computer
//! wakes in the background, and the message goes, under the id its shown
//! copy already has, as soon as the computer is up. Nothing on screen says
//! the computer was away. A wake that fails is the message's failure ("Not
//! delivered", with Retry), as any send's is.
use super::*;

/// A message in the chat, waiting for its cloud computer.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct WaitingSend {
    pub(crate) chat: String,
    pub(crate) text: String,
    pub(crate) message_id: String,
}

impl Composer {
    /// Take the draft as a waiting message when this conversation's cloud
    /// computer is coming up. `false` when it isn't, or when the message
    /// carries files or notes (those wait in the draft, as before).
    pub(super) fn wait_for_cloud_computer(&mut self, cx: &mut Context<Self>) -> bool {
        let state = self.state.read(cx);
        if !(state.cloud_computer_coming_up() || state.cloud_wake_failed()) {
            return false;
        }
        let Some(chat) = state.selected_chat.clone() else {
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
        let message_id = uuid::Uuid::new_v4().to_string();
        let echo = state.user_echo(
            &message_id,
            "t0".into(),
            text.clone(),
            chrono::Utc::now().timestamp_millis(),
        );
        self.state.update(cx, |s, cx| {
            s.push_echo(&chat, echo);
            s.begin_pending_send(&chat, &message_id, chrono::Utc::now());
            cx.notify();
        });
        self.waiting_sends.push_back(WaitingSend {
            chat: chat.clone(),
            text,
            message_id: message_id.clone(),
        });
        self.input.update(cx, |input, cx| input.set_text("", cx));
        self.failure = None;
        cx.emit(ComposerEvent::Sent {
            chat_id: chat,
            message_id,
        });
        // Asleep: the message asks it to wake. Starting or reconnecting, it
        // comes up on its own.
        crate::state::AppState::wake_computer(self.state.clone(), cx);
        cx.notify();
        true
    }

    /// The chat in the editor is being left: its waiting messages go from
    /// its computer's source instead, so they go whichever chat is in front
    /// (`RemoteComputerSource::wait`). Without a source they stay here.
    pub(super) fn hand_waiting_to_source(&mut self, cx: &mut Context<Self>) {
        let Some(source) = self.held_in.as_ref().map(|(source, _)| source.clone()) else {
            return;
        };
        let chat = self.current_key.clone();
        let (leaving, staying): (Vec<_>, Vec<_>) = std::mem::take(&mut self.waiting_sends)
            .into_iter()
            .partition(|waiting| waiting.chat == chat);
        self.waiting_sends = staying.into();
        if leaving.is_empty() {
            return;
        }
        source.update(cx, |source, cx| {
            source.wait(
                chat,
                leaving
                    .into_iter()
                    .map(|waiting| crate::computers::WaitingMessage {
                        text: waiting.text,
                        message_id: waiting.message_id,
                    }),
                cx,
            )
        });
    }

    /// The computer is up: send the first waiting message, under its id,
    /// exactly once, as Send would have sent it then. The user's draft
    /// meanwhile stays.
    ///
    /// The message's own overlay (its working line) is handed to that send
    /// first: left in place, the chat read busy on the message's own
    /// account, so it went to the queue, held for a turn that never came,
    /// and its shown copy read "Not delivered" (prod 2026-12-21). Only a
    /// turn really running queues it, and its queue row then shows it.
    pub(super) fn release_waiting_send(&mut self, cx: &mut Context<Self>) {
        let Some(waiting) = self.waiting_sends.front().cloned() else {
            return;
        };
        let up = {
            let state = self.state.read(cx);
            state.engine().is_some()
                && !state.computer_offline()
                && !state.cloud_computer_coming_up()
        };
        if !up || self.sending || waiting.chat != self.current_key {
            return;
        }
        // Its chat's configuration is read again after a reconnect: wait
        // until the message can go as written.
        match self.send_block(cx) {
            Some(None) => return,
            Some(Some(_)) => {
                self.report_send_block(cx);
                return;
            }
            None => {}
        }
        let own = self.state.update(cx, |s, _| {
            s.take_pending_send(&waiting.chat, &waiting.message_id)
        });
        let busy = self.run_live(cx);
        let steer = busy && self.enter_steers(cx);
        self.next_message_id = Some(waiting.message_id.clone());
        let sent = self.send(waiting.text.clone(), busy, steer, true, cx);
        self.next_message_id = None;
        if sent {
            self.waiting_sends.pop_front();
            if busy {
                self.state
                    .update(cx, |s, _| s.remove_echo(&waiting.chat, &waiting.message_id));
            }
        } else if let Some(own) = own {
            self.state
                .update(cx, |s, _| s.restore_pending_send(&waiting.chat, own));
        }
        cx.notify();
    }
}
