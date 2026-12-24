//! Stop in a cloud chat: which message it is pressed for, and its way there.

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
}
