//! Stop in a cloud chat: which message it is pressed for, and its way there.
use super::*;
use crate::submit::StopTarget;
use crate::turn_activity::cloud::{LAUNCH_ECHO, to_stop};

/// A Stop ends its turn well before this many seconds with its computer. An
/// agent that doesn't listen is ended by force after a few.
const STOP_ENDS_TURN: u32 = 10;

impl Composer {
    /// The turn `chat` shows, by the message it began with.
    pub(in crate::composer) fn shown_turn(&self, chat: &str, cx: &App) -> Option<String> {
        let state = self.state.read(cx);
        let shown = state.selected_chat.as_deref() == Some(chat);
        let mut entries = state.transcript.iter().rev().filter(|_| shown);
        let began = entries.find(|entry| entry.role == zuse_model::MessageRole::User);
        began.map(|entry| entry.id.clone())
    }

    /// A Stop of a turn no message began may reach nothing although it was
    /// taken: a computer on older software knows of none. If `turn` goes on,
    /// say so. Only time with its computer connected counts: a server switch
    /// or a wake holds the Stop up, and it still comes.
    pub(in crate::composer) fn watch_stop(
        &self,
        chat: String,
        turn: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if turn.is_none() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let mut left = STOP_ENDS_TURN;
            while left > 0 {
                let second = Duration::from_secs(1);
                cx.background_executor().timer(second).await;
                let connected = this.read_with(cx, |composer, cx| {
                    let goes_on = composer.shown_turn(&chat, cx) == turn;
                    let state = composer.state.read(cx);
                    (goes_on && composer.stoppable(&chat, cx)).then_some(
                        !state.remote_reconnecting
                            && state.connection == crate::state::ConnectionStatus::Ready,
                    )
                });
                match connected {
                    Ok(Some(connected)) => left -= u32::from(connected),
                    _ => return,
                }
            }
            let _ = this.update(cx, |composer, cx| {
                tracing::warn!(%chat, "a Stop was taken, and its turn goes on");
                composer.failure = Some("Stop failed: the reply is still running.".into());
                composer.failure_key = Some(chat);
                cx.notify();
            });
        })
        .detach();
    }

    /// What a Stop pressed in `chat` now is for. The message is named from
    /// the moment it is sent: its turn has no other name for a while.
    pub(in crate::composer) fn stop_target(&self, chat: &str, cx: &App) -> StopTarget {
        let state = self.state.read(cx);
        if state.selected_chat.as_deref() != Some(chat) {
            return StopTarget::Turn;
        }
        if let Some(record) = to_stop(self.cloud_records(), &state.transcript) {
            return StopTarget::Message(record.message_id.clone());
        }
        // A turn no record has (an Intern's own) runs: that one, not a
        // message sent meanwhile.
        if matches!(
            state.session_indicator(chat, chrono::Utc::now()),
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
        sent.map_or(StopTarget::Turn, |echo| {
            StopTarget::Message(echo.id.clone())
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

    /// A cloud chat, or an Intern's: that one runs on the connected computer,
    /// with the app's own state of a send in flight.
    fn open(intern: bool, cx: &mut gpui::TestAppContext) -> Chat {
        cx.update(crate::submit::started_again);
        if !intern {
            return Chat::new(cx);
        }
        let mut chat = Chat::connected(cx);
        chat.composer.update(cx, |c, cx| c.watch_outbox(cx));
        chat.earlier = chat.asked(methods::OUTBOX_WATCH, cx);
        chat
    }
    /// Whether anything shows as working: the chat with its Stop, and what
    /// the tab and the sidebar read.
    fn works(chat: &Chat, cx: &mut gpui::TestAppContext) -> bool {
        chat.composer.read_with(cx, |c, cx| {
            let activity = c.turn_activity(false, cx);
            let row = c
                .state
                .read(cx)
                .indicator_for("session", chrono::Utc::now());
            c.run_live(cx)
                || activity.indicator().is_some()
                || activity.line != crate::turn_activity::Line::None
                || row != crate::state::Indicator::None
        })
    }

    /// A Stop before the computer had the message ends "working" with it, and
    /// the next message has a Stop of its own (a88c, 2026-12-24: S2PJ1268
    /// stopped, then five presses for BX1HPZCC asked for nothing).
    #[gpui::test]
    fn a_stop_before_the_turn_leaves_the_next_message_its_own(cx: &mut gpui::TestAppContext) {
        for intern in [false, true] {
            let mut chat = open(intern, cx);
            let mut records = Vec::new();
            for text in ["one", "two", "three"] {
                chat.send(text, false, cx);
                let (request, message) = chat.handed_over(cx);
                let id = message.submit.message_id;
                chat.take(&request, cx);
                press(&chat, cx);
                let sent = asked(&mut chat, cx);
                assert_eq!(stops(&sent).len(), 1, "{intern} {text}: {sent:?}");
                let stop = stops(&sent)[0].clone();
                assert_eq!(*target(&stop), json!(id), "{intern} {text}");
                // Pressed again while it is on its way: asked already.
                press(&chat, cx);
                assert!(stops(&asked(&mut chat, cx)).is_empty(), "{intern} {text}");
                chat.answer(&stop, json!({"data":{"durablyAdmitted":true}}), cx);
                records.push(stopped(&id));
                chat.records = records.clone();
                chat.say(cx);
                assert!(!works(&chat, cx), "{intern} {text}");
            }
        }
    }

    /// Taken back into the composer, a message leaves nothing at work, also
    /// once the chat was left (a88c, 2026-12-24: minutes of "working").
    #[gpui::test]
    fn a_message_taken_back_leaves_nothing_at_work(cx: &mut gpui::TestAppContext) {
        for intern in [false, true] {
            let mut chat = open(intern, cx);
            chat.send("hello", false, cx);
            let (request, _) = chat.handed_over(cx);
            chat.saved(&request, cx);
            press(&chat, cx);
            let sent = asked(&mut chat, cx);
            chat.answer(stops(&sent)[0], json!({"outbox":true}), cx);
            let row = super::super::test_chat::row;
            chat.rows = vec![row(&request["params"], json!({"state":"cancelled"}))];
            chat.say(cx);
            assert_eq!(places(&chat, "hello", cx), ["composer"], "{intern}");
            assert!(!works(&chat, cx), "{intern}: taken back");
            let ack = chat.asked(methods::OUTBOX_ACK, cx);
            chat.answer(&ack, json!({}), cx);
            chat.rows.clear();
            chat.say(cx);
            assert!(!works(&chat, cx), "{intern}: let go of");
            // Sent again it is a new message, which works and can be stopped.
            chat.send("hello", false, cx);
            let (request, message) = chat.handed_over(cx);
            chat.take(&request, cx);
            assert!(works(&chat, cx), "{intern}: sent again");
            press(&chat, cx);
            let sent = asked(&mut chat, cx);
            let id = json!(message.submit.message_id);
            assert_eq!(*target(stops(&sent)[0]), id, "{intern}: sent again");
        }
    }

    /// Retry is a new attempt of a stopped message: it shows as working, also
    /// while the records still have the old one, and has its own Stop.
    #[gpui::test]
    fn a_retried_message_works_and_can_be_stopped(cx: &mut gpui::TestAppContext) {
        for intern in [false, true] {
            let mut chat = open(intern, cx);
            chat.send("hello", false, cx);
            let (request, message) = chat.handed_over(cx);
            let id = message.submit.message_id;
            chat.take(&request, cx);
            chat.records = vec![stopped(&id)];
            chat.say(cx);
            assert!(!works(&chat, cx), "{intern}: stopped");
            chat.composer.update(cx, |c, cx| {
                c.act_on_outcome(&id, zuse_protocol::messages::Verb::Retry, cx)
            });
            let sent = asked(&mut chat, cx);
            chat.answer(acts(&sent)[0], receipt(&id, "accepted"), cx);
            // A read from before the retry.
            chat.say(cx);
            assert!(!intern || works(&chat, cx), "retried");
            let mut again = stopped(&id);
            again["attempt"] = json!(2);
            again["state"] = json!("accepted");
            again["noticeOpen"] = json!(false);
            chat.records = vec![again];
            chat.say(cx);
            assert!(works(&chat, cx), "{intern}: its second attempt");
            press(&chat, cx);
            let sent = asked(&mut chat, cx);
            assert_eq!(*target(stops(&sent)[0]), json!(id), "{intern}");
            let mut over = stopped(&id);
            over["attempt"] = json!(2);
            chat.records = vec![over];
            chat.say(cx);
            assert!(!works(&chat, cx), "{intern}: stopped again");
        }
    }

    /// Two messages sent quickly: a Stop for the first leaves the second at
    /// work, whether or not its record is here, with a Stop of its own.
    #[gpui::test]
    fn a_stop_for_the_first_of_two_leaves_the_second_at_work(cx: &mut gpui::TestAppContext) {
        for intern in [false, true] {
            for recorded in [false, true] {
                let mut chat = open(intern, cx);
                let mut ids = Vec::new();
                for text in ["one", "two"] {
                    chat.send(text, false, cx);
                    let (request, message) = chat.handed_over(cx);
                    chat.take(&request, cx);
                    ids.push(message.submit.message_id);
                }
                let mut second = record(&ids[1], "accepted");
                second["acceptedAt"] = json!(2);
                let records = |first: &str| {
                    let mut records = vec![record(&ids[0], first)];
                    records.extend(recorded.then(|| second.clone()));
                    records
                };
                chat.records = records("started");
                chat.say(cx);
                press(&chat, cx);
                let sent = asked(&mut chat, cx);
                assert_eq!(*target(stops(&sent)[0]), json!(ids[0]));
                chat.answer(stops(&sent)[0], json!({"data":{}}), cx);
                chat.records = records("cancelled");
                chat.say(cx);
                assert!(works(&chat, cx), "{intern} {recorded}: the second");
                press(&chat, cx);
                let sent = asked(&mut chat, cx);
                assert_eq!(*target(stops(&sent)[0]), json!(ids[1]));
            }
        }
    }

    /// A turn no message of this app started (a thread's report, a schedule)
    /// is stopped too, each with a Stop of its own.
    #[gpui::test]
    fn an_interns_own_turns_each_have_a_stop(cx: &mut gpui::TestAppContext) {
        let mut chat = open(true, cx);
        chat.records = vec![record("message", "finished")];
        chat.say(cx);
        for turn in ["one", "two"] {
            chat.state.update(cx, |state, cx| {
                let now = chrono::Utc::now();
                let session = json!({"id":"s","chatId":"session","deviceId":"here",
                    "status":"working","startedAt":now,"updatedAt":now});
                state.sessions = vec![serde_json::from_value(session).unwrap()];
                cx.notify();
            });
            press(&chat, cx);
            let sent = asked(&mut chat, cx);
            assert_eq!(stops(&sent).len(), 1, "{turn}");
            assert_ne!(*target(stops(&sent)[0]), json!("message"), "{turn}");
            press(&chat, cx);
            assert!(stops(&asked(&mut chat, cx)).is_empty(), "{turn}: open");
            // The next turn starts before this app sees the last one end.
            chat.answer(stops(&sent)[0], json!({"data":{}}), cx);
        }
    }

    /// A server deploy cuts the connection for some seconds (a88c,
    /// 2026-12-24: the line and Stop were gone, as if the Intern had
    /// finished). The chat shows what it showed, and so does its row; Stop
    /// asks once; what the computer says when it is back counts.
    #[gpui::test]
    fn an_interns_turn_shows_the_same_while_its_computer_reconnects(cx: &mut gpui::TestAppContext) {
        use zuse_protocol::ChatIndicator;
        fn link(chat: &Chat, up: bool, cx: &mut gpui::TestAppContext) {
            chat.state.update(cx, |state, cx| {
                state.remote_reconnecting = !up;
                state.connection = if up {
                    crate::state::ConnectionStatus::Ready
                } else {
                    crate::state::ConnectionStatus::Failed("Reconnecting".into())
                };
                cx.notify();
            });
        }
        fn hear(chat: &Chat, status: &str, ago: i64, cx: &mut gpui::TestAppContext) {
            chat.state.update(cx, |state, cx| {
                let at = chrono::Utc::now() - chrono::Duration::seconds(ago);
                let session = json!({"id":"s","chatId":"session","deviceId":"here",
                    "status":status,"startedAt":at,"updatedAt":at,
                    "backgroundTasks":[{"id":"b","kind":"shell","description":"dev server",
                        "startedAt":at}]});
                state.sessions = vec![serde_json::from_value(session).unwrap()];
                cx.notify();
            });
        }
        /// The line and turn, whether Stop shows, the row, background work.
        fn shown(
            chat: &Chat,
            cx: &mut gpui::TestAppContext,
        ) -> (crate::turn_activity::TurnActivity, bool, ChatIndicator, u32) {
            chat.composer.read_with(cx, |c, cx| {
                let (state, now) = (c.state.read(cx), chrono::Utc::now());
                (
                    crate::turn_activity::TurnActivity::local(state, "session", now),
                    c.run_live(cx),
                    state.display_status_for(&state.chats[0], now),
                    state.background_work_for("session", now),
                )
            })
        }
        let mut chat = open(true, cx);
        hear(&chat, "working", 10, cx);
        let before = shown(&chat, cx);
        assert!(before.1, "Stop shows");
        assert_eq!((before.2, before.3), (ChatIndicator::Working, 1));

        link(&chat, false, cx);
        assert_eq!(shown(&chat, cx), before, "nothing changes on screen");
        press(&chat, cx);
        press(&chat, cx);
        let sent = asked(&mut chat, cx);
        assert_eq!(stops(&sent).len(), 1, "asked once: {sent:?}");

        // Back, and the Stop is still on its way: nothing asks again.
        link(&chat, true, cx);
        assert_eq!(shown(&chat, cx), before);
        assert!(stops(&asked(&mut chat, cx)).is_empty());
        chat.answer(stops(&sent)[0], json!({"data":{}}), cx);
        hear(&chat, "idle", 0, cx);
        assert!(!works(&chat, cx), "it ended meanwhile");
        assert_eq!(shown(&chat, cx).2, ChatIndicator::Idle);

        // A Stop the server never got says so.
        hear(&chat, "working", 0, cx);
        link(&chat, false, cx);
        press(&chat, cx);
        let sent = asked(&mut chat, cx);
        chat.error(stops(&sent)[0], "unreachable", cx);
        assert!(chat.failure(cx).is_some(), "never silently nothing");

        // Its last word doesn't count forever, for the row or the chat.
        hear(&chat, "working", 60, cx);
        let (activity, stop, row, background) = shown(&chat, cx);
        assert_eq!(activity, Default::default());
        assert!(!stop && background == 0 && row == ChatIndicator::Idle);

        // One that is away for good, or asleep, works on nothing.
        hear(&chat, "working", 0, cx);
        chat.state.update(cx, |state, _| {
            state.remote_reconnecting = false;
            let controller = chat.controller.clone();
            state.open_test_cloud_computer(crate::state::CloudTarget {
                controller,
                subject: "owner".into(),
                organization: None,
                workspace: "task".into(),
                initial_session: "session".into(),
            });
            state.connection = crate::state::ConnectionStatus::Failed(
                zuse_engine::cloud::environment::PAUSED_MESSAGE.into(),
            );
            assert!(state.computer_offline());
        });
        let (activity, stop, row, _) = shown(&chat, cx);
        assert_eq!(activity, Default::default());
        assert!(!stop && row == ChatIndicator::Idle, "asleep: {row:?}");
    }

    /// ZAP-78: a Stop was taken and the reply ran to its end, without a word.
    #[gpui::test]
    fn a_stop_that_reached_nothing_says_so(cx: &mut gpui::TestAppContext) {
        for after in ["runs on", "ended", "next turn", "reconnects"] {
            let mut chat = open(true, cx);
            chat.say(cx);
            let began = |chat: &Chat, id: &str, cx: &mut gpui::TestAppContext| {
                let entry =
                    json!({"id":id,"role":"user","createdAt":1,"deviceId":"here","parts":[]});
                let now = chrono::Utc::now();
                let session = json!({"id":"s","chatId":"session","deviceId":"here",
                    "status":"working","startedAt":now,"updatedAt":now});
                chat.state.update(cx, |state, cx| {
                    state
                        .transcript
                        .push(serde_json::from_value(entry).unwrap());
                    state.sessions = vec![serde_json::from_value(session).unwrap()];
                    cx.notify();
                });
            };
            began(&chat, "opening", cx);
            press(&chat, cx);
            let sent = asked(&mut chat, cx);
            chat.answer(stops(&sent)[0], json!({"data":{"noCurrentRun":true}}), cx);
            assert_eq!(chat.failure(cx), None, "{after}: not known yet");
            match after {
                "ended" => chat.state.update(cx, |state, cx| {
                    state.sessions.clear();
                    cx.notify();
                }),
                "next turn" => began(&chat, "report", cx),
                // A server switch: the Stop waits for the computer.
                "reconnects" => chat.state.update(cx, |state, cx| {
                    state.remote_reconnecting = true;
                    cx.notify();
                }),
                _ => {}
            }
            for _ in 0..11 {
                chat.wait(Duration::from_secs(1), cx);
            }
            let said = chat
                .failure(cx)
                .is_some_and(|said| said.starts_with("Stop failed"));
            assert_eq!(said, after == "runs on", "{after}");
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
