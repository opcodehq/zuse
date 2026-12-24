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

    /// A message the server has but nothing runs yet is cancelled: it never
    /// starts, with no error.
    #[gpui::test]
    fn a_stop_cancels_a_message_nothing_runs_for_yet(cx: &mut gpui::TestAppContext) {
        let mut chat = Chat::new(cx);
        chat.records = vec![record("message", "accepted")];
        chat.say(cx);
        press(&chat, cx);
        let sent = asked(&mut chat, cx);
        let reply = json!({"data":{"durablyAdmitted":true,"noCurrentRun":true}});
        chat.answer(stops(&sent)[0], reply, cx);
        let sent = asked(&mut chat, cx);
        let cancel = acts(&sent)[0].clone();
        assert_eq!(cancel["params"]["messageId"], "message");
        assert_eq!(cancel["params"]["act"]["verb"], "cancel");
        chat.answer(&cancel, receipt("message", "cancelled"), cx);
        assert!(stops(&asked(&mut chat, cx)).is_empty());
        assert_eq!(chat.failure(cx), None);
    }

    /// Stop on a message this app has just sent: it is taken back wherever it
    /// is, and stopped if its computer was faster.
    #[gpui::test]
    fn a_stop_takes_back_a_message_still_on_its_way(cx: &mut gpui::TestAppContext) {
        for (answer, stopped) in [
            (json!({"outbox":true}), false),
            (receipt("", "cancelled"), false),
            (receipt("", "delivered"), true),
            (receipt("", "started"), true),
        ] {
            // Each is an app of its own: the last one's message still stands
            // in line there.
            cx.update(crate::submit::started_again);
            let mut chat = Chat::new(cx);
            chat.send("hello", false, cx);
            let (_, message) = chat.handed_over(cx);
            let id = message.submit.message_id;
            press(&chat, cx);
            let sent = asked(&mut chat, cx);
            assert!(stops(&sent).is_empty(), "the server may not have it");
            let cancel = acts(&sent)[0].clone();
            assert_eq!(cancel["params"]["messageId"], json!(id));
            let mut reply = answer.clone();
            if reply["receipt"].is_object() {
                reply["receipt"]["messageId"] = json!(id);
            }
            chat.answer(&cancel, reply, cx);
            let sent = asked(&mut chat, cx);
            let stops = stops(&sent);
            assert_eq!(stops.len(), usize::from(stopped), "{answer}");
            assert!(stops.iter().all(|stop| *target(stop) == json!(id)));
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
