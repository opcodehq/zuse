//! Stop in a cloud chat: which message it is pressed for, and its way there.
use super::*;
use crate::submit::StopTarget;
use crate::turn_activity::cloud::{LAUNCH_ECHO, to_stop};

impl Composer {
    /// What a Stop pressed in `chat` now is for. The message is named from
    /// the moment it is sent: its turn has no other name for a while.
    pub(in crate::composer) fn stop_target(&self, chat: &str, cx: &App) -> StopTarget {
        let state = self.state.read(cx);
        let Some(facts) = self
            .cloud_turn_facts(cx)
            .filter(|_| state.selected_chat.as_deref() == Some(chat))
        else {
            return StopTarget::Turn;
        };
        if let Some(record) = to_stop(facts.records, facts.transcript) {
            return StopTarget::Message {
                id: record.message_id.clone(),
                recorded: true,
            };
        }
        // A turn no record has (an Intern's own) runs: that one, not a
        // message sent meanwhile.
        if matches!(
            facts.local.indicator,
            Indicator::Working | Indicator::AwaitingInput
        ) {
            return StopTarget::Turn;
        }
        // Sent here, and not in the server's records yet.
        let sent = state
            .pending_echoes()
            .iter()
            .filter(|echo| echo.role == zuse_model::MessageRole::User)
            .filter(|echo| !echo.id.starts_with(LAUNCH_ECHO))
            .max_by_key(|echo| echo.created_at);
        sent.map_or(StopTarget::Turn, |echo| StopTarget::Message {
            id: echo.id.clone(),
            recorded: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_chat::Chat;
    use crate::composer::*;
    use serde_json::{Value, json};

    /// The server's record of message `id`. No turn of its computer shows in
    /// this app yet, as for the first second after a message is sent.
    fn record(id: &str, state: &str) -> Value {
        json!({"messageId":id,"sessionId":"session","state":state,"attempt":1,
            "revision":1,"acceptedAt":1,"input":{"text":id}})
    }
    fn press(chat: &Chat, cx: &mut gpui::TestAppContext) {
        chat.composer.update(cx, |c, cx| {
            assert!(c.run_live(cx), "Stop shows");
            c.interrupt_selected(cx);
        });
    }
    /// Everything the app has asked of its engine since, withdrawals too.
    fn asked(chat: &mut Chat, cx: &mut gpui::TestAppContext) -> Vec<Value> {
        std::iter::from_fn(|| chat.next(cx)).collect()
    }
    fn stops(asked: &[Value]) -> Vec<&Value> {
        let command = |ask: &&Value| ask["method"] == methods::CLOUD_TASK_COMMAND;
        asked.iter().filter(command).collect()
    }
    fn withdrawn(asked: &[Value], request: &Value) -> bool {
        asked
            .iter()
            .any(|frame| frame["cancel"] == true && frame["id"] == request["id"])
    }

    /// The film of 2026-12-24: Stop was pressed as the computer took the
    /// message, the next change on screen withdrew it, and the whole answer
    /// ran through.
    #[gpui::test]
    fn a_stop_is_never_withdrawn_by_what_the_screen_shows_next(cx: &mut gpui::TestAppContext) {
        for (before, after) in [
            ("accepted", "delivered"),
            ("delivered", "started"),
            ("started", "started"),
        ] {
            let mut chat = Chat::new(cx);
            chat.records = vec![record("message", before)];
            chat.say(cx);
            press(&chat, cx);
            let sent = asked(&mut chat, cx);
            let stop = stops(&sent)[0].clone();
            assert_eq!(
                stop["params"]["request"]["action"]["payload"]["kind"],
                "interrupt"
            );
            chat.records = vec![record("message", after)];
            chat.say(cx);
            chat.state.update(cx, |_, cx| cx.notify());
            let after_change = asked(&mut chat, cx);
            assert!(
                !withdrawn(&after_change, &stop),
                "{before}: {after_change:?}"
            );
            // Still on its way: pressing again asks nothing twice.
            press(&chat, cx);
            assert!(stops(&asked(&mut chat, cx)).is_empty(), "{before}");
        }
    }

    /// Leaving the chat, or its window closing, stops no Stop.
    #[gpui::test]
    fn a_stop_goes_on_when_its_chat_closes(cx: &mut gpui::TestAppContext) {
        let mut chat = Chat::new(cx);
        chat.records = vec![record("message", "started")];
        chat.say(cx);
        press(&chat, cx);
        let sent = asked(&mut chat, cx);
        let stop = stops(&sent)[0].clone();
        chat.composer = cx.new(|cx| {
            let elsewhere = cx.new(|_| crate::state::AppState::new());
            Composer::new(elsewhere, cx)
        });
        let after = asked(&mut chat, cx);
        assert!(!withdrawn(&after, &stop), "{after:?}");
    }

    fn target(request: &Value) -> &Value {
        &request["params"]["request"]["action"]["messageId"]
    }
    fn acts(asked: &[Value]) -> Vec<&Value> {
        let act = |ask: &&Value| ask["method"] == methods::ACT_ON_MESSAGE;
        asked.iter().filter(act).collect()
    }
    fn receipt(id: &str, state: &str) -> Value {
        json!({"receipt":{"messageId":id,"state":state,"attempt":1,"revision":2}})
    }

    /// Stop names the message it was pressed for, so it can't take a later
    /// one: the one that runs, not one sent to wait behind it.
    #[gpui::test]
    fn a_stop_names_the_message_it_was_pressed_for(cx: &mut gpui::TestAppContext) {
        for state in ["accepted", "delivered", "started"] {
            let mut chat = Chat::new(cx);
            let mut behind = record("behind", "held");
            behind["position"] = json!(1);
            behind["heldReason"] = json!("turn-running");
            behind["intent"] = json!("queue");
            behind["acceptedAt"] = json!(2);
            chat.records = vec![record("message", state), behind];
            chat.say(cx);
            press(&chat, cx);
            let sent = asked(&mut chat, cx);
            assert_eq!(target(stops(&sent)[0]), "message", "{state}");
            assert!(acts(&sent).is_empty(), "{state}");
            // It ended a turn: nothing more is asked.
            let reply = json!({"data":{"durablyAdmitted":true,"noCurrentRun":false}});
            chat.answer(stops(&sent)[0], reply, cx);
            let more = asked(&mut chat, cx);
            assert!(stops(&more).is_empty() && acts(&more).is_empty(), "{state}");
        }
    }

    /// Every place a cloud chat shows a message `text`: its transcript, on its
    /// way, ended without running, the queue, the composer.
    fn places(chat: &Chat, text: &str, cx: &mut gpui::TestAppContext) -> Vec<&'static str> {
        let mut at = Vec::new();
        let on_its_way = chat.echoed(cx).into_iter();
        at.extend(
            on_its_way
                .filter(|(_, it)| it == text)
                .map(|_| "on its way"),
        );
        chat.state.read_with(cx, |state, _| {
            let shown = |entry: &&zuse_model::SessionMessageEntry| {
                entry.parts.iter().any(
                    |part| matches!(part, zuse_model::MessagePart::Text { text: it, .. } if it == text),
                )
            };
            at.extend(state.transcript.iter().filter(shown).map(|_| "transcript"));
            let unrun = state.unrun(false).into_iter();
            at.extend(unrun.filter(shown).map(|_| "stopped"));
        });
        let queued = chat.queued(cx).into_iter();
        at.extend(queued.filter(|it| it == text).map(|_| "queue"));
        let draft = chat.draft(cx);
        at.extend(draft.matches(text).map(|_| "composer"));
        at
    }
    /// The server's record of a message a Stop ended before its turn began.
    fn stopped(id: &str) -> Value {
        json!({"messageId":id,"sessionId":"session","state":"interrupted","attempt":1,
            "revision":2,"acceptedAt":1,"outcomeCode":"stopped","noticeOpen":true,
            "canRetry":true,"input":{"text":"hello"}})
    }

    /// A Stop on a message whose turn hasn't begun never removes what was
    /// written (a88c, 2026-12-24: record E9B2X0MF was gone after leaving the
    /// chat). The server has the message, with its record here or not yet: the
    /// Stop names it, and it stays in its place with Retry.
    #[gpui::test]
    fn a_stop_before_the_turn_keeps_the_message_with_retry(cx: &mut gpui::TestAppContext) {
        for recorded in [false, true] {
            // Each is an app of its own.
            cx.update(crate::submit::started_again);
            let mut chat = Chat::new(cx);
            chat.send("hello", false, cx);
            let (request, message) = chat.handed_over(cx);
            let id = message.submit.message_id;
            chat.take(&request, cx);
            if recorded {
                let mut accepted = record(&id, "accepted");
                accepted["input"]["text"] = json!("hello");
                chat.records = vec![accepted];
                chat.say(cx);
            }
            press(&chat, cx);
            let sent = asked(&mut chat, cx);
            assert!(acts(&sent).is_empty(), "cancel is Remove: {sent:?}");
            let stop = stops(&sent)[0].clone();
            assert_eq!(*target(&stop), json!(id));
            // Even an answer that nothing ran asks for nothing more.
            let reply = json!({"data":{"durablyAdmitted":true,"noCurrentRun":recorded}});
            chat.answer(&stop, reply, cx);
            let more = asked(&mut chat, cx);
            assert!(stops(&more).is_empty() && acts(&more).is_empty());
            assert_eq!(chat.failure(cx), None);
            // The record takes the place of the grey line, and nothing works.
            chat.records = vec![stopped(&id)];
            chat.say(cx);
            for reopened in [false, true] {
                if reopened {
                    chat.reopen(cx);
                    chat.say(cx);
                }
                assert_eq!(places(&chat, "hello", cx), ["stopped"], "{reopened}");
                let state = chat.state.clone();
                let note = state.read_with(cx, |state, _| state.message_notes[&id].clone());
                let note = note.failed.expect("why it stands there");
                assert!(note.said.starts_with("Message stopped"), "{}", note.said);
                assert!(note.can_retry);
                chat.composer
                    .read_with(cx, |c, cx| assert!(!c.run_live(cx)));
            }
            // Retry runs that message once more, and it is there once.
            for _ in 0..2 {
                chat.composer.update(cx, |c, cx| {
                    c.act_on_outcome(&id, zuse_protocol::messages::Verb::Retry, cx)
                });
            }
            let sent = asked(&mut chat, cx);
            assert_eq!(acts(&sent).len(), 1);
            assert_eq!(acts(&sent)[0]["params"]["act"]["verb"], "retry");
            chat.answer(acts(&sent)[0], receipt(&id, "accepted"), cx);
            let mut again = stopped(&id);
            again["state"] = json!("accepted");
            again["attempt"] = json!(2);
            again["noticeOpen"] = json!(false);
            chat.records = vec![again];
            chat.say(cx);
            assert_eq!(places(&chat, "hello", cx), ["on its way"]);
        }
    }

    /// Still in this device's outbox: it doesn't leave, and what was written
    /// is back in the composer, also after the chat was left.
    #[gpui::test]
    fn a_stop_on_a_message_still_here_returns_it_to_the_composer(cx: &mut gpui::TestAppContext) {
        let mut chat = Chat::new(cx);
        chat.send("hello", false, cx);
        let (request, message) = chat.handed_over(cx);
        chat.saved(&request, cx);
        press(&chat, cx);
        let sent = asked(&mut chat, cx);
        assert!(acts(&sent).is_empty(), "cancel is Remove: {sent:?}");
        let stop = stops(&sent)[0].clone();
        assert_eq!(*target(&stop), json!(message.submit.message_id));
        chat.answer(&stop, json!({"outbox":true}), cx);
        assert_eq!(places(&chat, "hello", cx), ["on its way"]);
        let row = super::super::test_chat::row;
        chat.rows = vec![row(&request["params"], json!({"state":"cancelled"}))];
        chat.say(cx);
        assert_eq!(places(&chat, "hello", cx), ["composer"]);
        let ack = chat.asked(methods::OUTBOX_ACK, cx);
        chat.answer(&ack, json!({}), cx);
        chat.rows.clear();
        chat.say(cx);
        assert_eq!(places(&chat, "hello", cx), ["composer"]);
        assert_eq!(chat.failure(cx), None);
    }

    /// A Stop pressed before the engine has the message waits for that: an id
    /// the server doesn't know means "stop whatever runs" there. One that
    /// couldn't be saved is in the composer, and there is nothing to stop.
    #[gpui::test]
    fn a_stop_is_never_ahead_of_its_message(cx: &mut gpui::TestAppContext) {
        for saved in [true, false] {
            cx.update(crate::submit::started_again);
            let mut chat = Chat::new(cx);
            chat.send("hello", false, cx);
            let (request, message) = chat.handed_over(cx);
            press(&chat, cx);
            assert!(
                asked(&mut chat, cx).is_empty(),
                "the engine may not have it"
            );
            if saved {
                chat.saved(&request, cx);
            } else {
                chat.error(&request, "disk full", cx);
            }
            let sent = asked(&mut chat, cx);
            assert!(acts(&sent).is_empty());
            let stops = stops(&sent);
            assert_eq!(stops.len(), usize::from(saved));
            let id = json!(message.submit.message_id);
            assert!(stops.iter().all(|stop| *target(stop) == id));
            if !saved {
                assert_eq!(places(&chat, "hello", cx), ["composer"]);
            }
        }
    }

    /// A Stop that didn't get through says so, and Stop works again.
    #[gpui::test]
    fn a_stop_that_did_not_get_through_says_so(cx: &mut gpui::TestAppContext) {
        let mut chat = Chat::new(cx);
        chat.records = vec![record("message", "started")];
        chat.say(cx);
        press(&chat, cx);
        let sent = asked(&mut chat, cx);
        chat.error(stops(&sent)[0], "unreachable", cx);
        let failure = chat.failure(cx).expect("a failure on screen");
        assert!(failure.starts_with("Stop failed"), "{failure}");
        asked(&mut chat, cx);
        press(&chat, cx);
        assert_eq!(stops(&asked(&mut chat, cx)).len(), 1);
    }

    /// The button and the shortcuts read one judgement: Escape stops a turn
    /// as soon as Stop shows.
    #[gpui::test]
    fn escape_can_stop_as_soon_as_the_button_shows(cx: &mut gpui::TestAppContext) {
        let mut chat = Chat::new(cx);
        chat.records = vec![record("message", "accepted")];
        chat.say(cx);
        chat.composer.update(cx, |c, cx| {
            assert_eq!(c.button_mode(cx), SendButtonMode::Stop);
            assert!(c.stoppable("session", cx));
            assert!(!c.is_interrupting("session", cx));
            c.interrupt_selected(cx);
            assert!(c.is_interrupting("session", cx));
        });
    }
}
