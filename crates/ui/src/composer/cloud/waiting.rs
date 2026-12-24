//! A cloud chat's waiting messages: its queue list, read from the server's
//! records alone.
//!
//! ```text
//! records the server placed in the queue (intent `queue`, with a position)
//!   ─▶ the queue's rows, in the order they will be sent
//!   id        messageId: what every act on the row names
//!   text      input.text          files   input's, as the chat names them
//!   revision  what Edit, Move, Send next and Steer name
//! this device's queued sends the records don't know yet ─▶ after them
//! the read's `paused` ─▶ whether the queue is paused, rows or not
//! ```
//!
//! A record placed to run (intent `run`) is never a row, also while it waits
//! for its computer: it shows as the chat's working line alone.
use super::sending::with_file_names;
use super::*;
use crate::turn_activity::cloud::queued;
use zuse_doc::QueuedMessage;
use zuse_protocol::messages::{MessageRecord, MessageState, held};

/// The records that wait in the queue, in the order they will be sent.
pub(in crate::composer) fn waiting(records: &[MessageRecord]) -> Vec<&MessageRecord> {
    let mut waiting: Vec<_> = records.iter().filter(|record| queued(record)).collect();
    waiting.sort_by_key(|record| (record.position, record.accepted_at));
    waiting
}

/// Whether a message that waited belongs in the chat now: the server took it
/// out of the queue to run it. One that ended without running has its row
/// from [`AppState::set_unrun`].
fn released(record: &MessageRecord) -> bool {
    use MessageState::{Accepted, Delivered, Finished, Held, Started};
    let runs = matches!(
        record.state,
        Accepted | Held | Delivered | Started | Finished
    );
    !queued(record) && !record.internal() && (runs || record.started_at.is_some())
}

/// A waiting record as the queue's row.
fn row(record: &MessageRecord) -> QueuedMessage {
    let input = &record.input;
    // Files a server holds by their reference, files on the computer by
    // their path there.
    let held = input.attachments.iter();
    let mut attachments: Vec<String> = held
        .filter_map(|asset| zuse_engine::cloud::task_commands::asset_ref(asset).ok())
        .collect();
    attachments.extend(input.computer_files.iter().cloned());
    QueuedMessage {
        id: record.message_id.clone(),
        text: input.text.clone(),
        attachments,
        hold_for_turn_end: true,
        issued_by: String::new(),
        issued_at: record.accepted_at,
        edited_at: None,
        // An act wins over the edit an older app holds it for, so nothing
        // blocks a row here.
        delivery_gate: None,
    }
}

/// What the queue's header says while its first message waits for the
/// computer. A hold a person must act on has its own notice.
fn hold_wording(reason: &str) -> Option<&'static str> {
    (reason == held::COMPUTER_ASLEEP).then_some("Waiting: sends when the computer wakes")
}

impl Composer {
    /// The server's records of the chat in front: every message that is not
    /// over and the newest finished ones.
    pub(crate) fn cloud_records(&self) -> &[MessageRecord] {
        self.cloud.sending.records()
    }

    /// The records as a read of them would leave them.
    #[cfg(test)]
    pub(crate) fn set_cloud_records(&mut self, records: Vec<MessageRecord>) {
        self.cloud.sending.set_records(records);
    }

    /// The server's record of the waiting message the queue lists as `id`.
    pub(crate) fn cloud_queue_record(&self, id: &str) -> Option<&MessageRecord> {
        let mut waiting = self.cloud_records().iter().filter(|record| queued(record));
        waiting.find(|record| record.message_id == id)
    }

    /// Why the server holds the queue's first message, for the queue's
    /// header.
    pub(crate) fn cloud_queue_hold(&self) -> Option<&'static str> {
        let first = waiting(self.cloud_records()).into_iter().next()?;
        hold_wording(first.held_reason.as_deref()?)
    }

    /// Show what the records say waits in `chat`, the conversation they were
    /// read for. The queue is paused when the read says so, and only then.
    pub(in crate::composer) fn show_waiting(&self, chat: &str, cx: &mut Context<Self>) {
        let records = self.cloud_records();
        let waiting = waiting(records);
        let rows: Vec<_> = waiting.iter().map(|record| row(record)).collect();
        let sends: HashMap<String, String> = waiting
            .iter()
            .map(|record| (record.message_id.clone(), record.message_id.clone()))
            .collect();
        let internal = waiting.iter().filter(|record| record.internal());
        let internal = internal.map(|record| record.message_id.clone()).collect();
        let released: Vec<_> = records
            .iter()
            .filter(|record| released(record))
            .map(|record| (record.message_id.clone(), with_file_names(record)))
            .collect();
        let paused = self.cloud.sending.paused();
        let recorded: HashSet<&str> = records
            .iter()
            .map(|record| record.message_id.as_str())
            .collect();
        self.state.update(cx, |state, cx| {
            let before = (state.queue.clone(), state.selected_queue_paused());
            state.set_queue_paused(chat, paused);
            state.leave_queue_for_chat(chat, released);
            let known = |message: &str| recorded.contains(message);
            state.apply_cloud_queue(chat, rows, sends, internal, known);
            if before != (state.queue.clone(), state.selected_queue_paused()) {
                cx.notify();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(id: &str, state: MessageState) -> MessageRecord {
        serde_json::from_value(json!({
            "messageId": id, "sessionId": "session", "state": state, "attempt": 1,
            "revision": 1, "acceptedAt": 1, "input": {"text": id},
        }))
        .expect("a record")
    }
    fn held_at(id: &str, position: i64, reason: &str) -> MessageRecord {
        MessageRecord {
            position: Some(position),
            held_reason: Some(reason.into()),
            intent: Intent::Queue,
            ..record(id, MessageState::Held)
        }
    }

    /// The queue lists exactly the records the server placed there, by
    /// their position: never by when they were accepted, never one that
    /// runs or is over, never one placed to run that waits for its computer.
    #[test]
    fn the_queue_is_the_records_placed_in_it_by_position() {
        let mut moved_up = held_at("typed-last", 1, held::TURN_RUNNING);
        moved_up.accepted_at = 9;
        moved_up.revision = 7;
        let mut older_app = held_at("message-older", 2, held::EARLIER_MESSAGE);
        older_app.queue_id = Some("queue-older".into());
        older_app.input.computer_files = vec!["/data/uploads/1-notes.txt".into()];
        let about_to_run = MessageRecord {
            intent: Intent::Run,
            ..held_at("sent-to-a-sleeping-computer", 0, held::COMPUTER_ASLEEP)
        };
        let records = vec![
            record("running", MessageState::Started),
            about_to_run,
            held_at("typed-first", 3, held::EARLIER_MESSAGE),
            record("done", MessageState::Finished),
            older_app,
            moved_up,
        ];
        let rows: Vec<_> = waiting(&records).into_iter().map(row).collect();
        let ids: Vec<_> = rows.iter().map(|row| row.id.as_str()).collect();
        // A row is listed under its message id, which every act names, also
        // when an older app queued it under another id.
        assert_eq!(ids, ["typed-last", "message-older", "typed-first"]);
        assert_eq!(rows[0].text, "typed-last");
        assert_eq!(rows[1].attachments, ["/data/uploads/1-notes.txt"]);
        assert!(rows.iter().all(|row| row.delivery_gate.is_none()));
    }

    use super::super::test_chat::Chat;

    /// A record as the server sends it: `position` only while it waits.
    fn sent(id: &str, state: &str, position: Option<i64>, revision: i64) -> Value {
        let mut record = json!({"messageId":id,"sessionId":"session","state":state,"attempt":1,
            "revision":revision,"acceptedAt":revision,"input":{"text":id}});
        if let Some(position) = position {
            record["position"] = json!(position);
            record["heldReason"] = json!(held::TURN_RUNNING);
            record["intent"] = json!("queue");
        }
        record
    }
    /// The chat's row, with its saved choices confirmed: its queue acts.
    fn open(chat: &Chat, cx: &mut gpui::TestAppContext) {
        chat.state.update(cx, |state, _| {
            state.chats = vec![
                serde_json::from_value(json!({"id":"session","deviceId":"cloud:task",
                    "archived":false,"cwd":".","createdAt":"2026-12-01T00:00:00Z",
                    "config":{"harness":"codex","model":"gpt-6.1-sol","reasoning":null,
                        "modelOptions":{},"sandbox":"danger-full-access"}}))
                .unwrap(),
            ];
            state.confirm_configuration_for_test();
        });
    }
    fn asked_of_a_queue(chat: &mut Chat, cx: &mut gpui::TestAppContext) -> Vec<Value> {
        let queue = [methods::WATCH_QUEUE, methods::CLOUD_RPC];
        std::iter::from_fn(|| chat.next(cx))
            .filter(|asked| queue.iter().any(|method| asked["method"] == *method))
            .collect()
    }

    /// A cloud chat's queue is what its records say waits, in their order,
    /// and nothing else is read for it. A message that stops waiting leaves
    /// by its record alone.
    #[gpui::test]
    fn a_cloud_chats_queue_is_its_waiting_records(cx: &mut gpui::TestAppContext) {
        let mut chat = Chat::new(cx);
        chat.records = vec![
            sent("running", "started", None, 1),
            sent("typed first", "held", Some(2), 4),
            sent("typed last", "held", Some(1), 9),
        ];
        chat.say(cx);
        assert_eq!(chat.queued(cx), ["typed last", "typed first"]);
        chat.records[2] = sent("typed last", "started", None, 10);
        chat.say(cx);
        assert_eq!(chat.queued(cx), ["typed first"]);
        chat.records[1] = sent("typed first", "cancelled", None, 11);
        chat.say(cx);
        assert!(chat.queued(cx).is_empty());
        assert_eq!(asked_of_a_queue(&mut chat, cx), Vec::<Value>::new());
    }

    /// A message queued here shows at once and stays, inert, until the
    /// records know it; from then on its record alone says whether it waits.
    #[gpui::test]
    fn a_message_queued_here_shows_until_its_record_says_what_it_does(
        cx: &mut gpui::TestAppContext,
    ) {
        for ran_at_once in [false, true] {
            let mut chat = Chat::new(cx);
            chat.records = vec![sent("earlier", "held", Some(1), 2)];
            chat.say(cx);
            chat.queue("and this", cx);
            assert_eq!(chat.queued(cx), ["earlier", "and this"]);
            let (request, message) = chat.handed_over(cx);
            let id = message.submit.message_id.clone();
            // The server took it; no read of the records has it yet.
            chat.take(&request, cx);
            assert_eq!(chat.queued(cx), ["earlier", "and this"]);
            let inert = |chat: &Chat, cx: &mut gpui::TestAppContext| {
                chat.state
                    .read_with(cx, |state, _| state.optimistic_queued(&id).is_some())
            };
            assert!(inert(&chat, cx));
            let mut record = sent(&id, "held", Some(2), 3);
            record["input"]["text"] = json!("and this");
            if ran_at_once {
                record = sent(&id, "started", None, 3);
            }
            chat.records.push(record);
            chat.say(cx);
            assert!(!inert(&chat, cx));
            let waits: &[&str] = if ran_at_once {
                &["earlier"]
            } else {
                &["earlier", "and this"]
            };
            assert_eq!(chat.queued(cx), waits);
        }
    }

    /// From Enter until its row in the chat, a queued message is on screen
    /// once: in the queue, or in the chat before the transcript has it.
    #[gpui::test]
    fn a_queued_message_is_shown_once_in_every_state(cx: &mut gpui::TestAppContext) {
        let shown = |chat: &Chat, id: &str, cx: &mut gpui::TestAppContext| {
            chat.state.read_with(cx, |state, _| {
                let queued = state.queue.iter().filter(|row| row.id == id).count();
                let in_chat = state.transcript.iter().chain(state.pending_echoes());
                let in_chat = in_chat.chain(state.unrun(false));
                (queued, in_chat.filter(|entry| entry.id == id).count())
            })
        };
        let earlier = |chat: &Chat, cx: &mut gpui::TestAppContext| {
            chat.state.read_with(cx, |s, _| {
                s.user_echo("earlier", "p".into(), "Hi".into(), 1)
            })
        };
        // Its first read says it waits, or that it already left the queue.
        for (waits, never_ran) in [(true, false), (false, false), (true, true)] {
            let mut chat = Chat::new(cx);
            let before = earlier(&chat, cx);
            chat.state
                .update(cx, |state, _| state.apply_transcript(vec![before.clone()]));
            chat.queue("and this", cx);
            let (request, message) = chat.handed_over(cx);
            let id = message.submit.message_id;
            assert_eq!(shown(&chat, &id, cx), (1, 0), "sent");
            chat.take(&request, cx);
            assert_eq!(shown(&chat, &id, cx), (1, 0), "taken");
            if waits {
                chat.records = vec![sent(&id, "held", Some(1), 3)];
                chat.say(cx);
                assert_eq!(shown(&chat, &id, cx), (1, 0), "waiting");
            }
            for (state, revision) in [("accepted", 4), ("held", 5), ("delivered", 6)] {
                chat.records = vec![sent(&id, state, None, revision)];
                chat.say(cx);
                assert_eq!(shown(&chat, &id, cx), (0, 1), "{state}, {waits}");
            }
            if never_ran {
                chat.records = vec![sent(&id, "failed", None, 7)];
                chat.say(cx);
                assert_eq!(shown(&chat, &id, cx), (0, 1), "failed");
                continue;
            }
            chat.records = vec![sent(&id, "started", None, 7)];
            chat.say(cx);
            assert_eq!(shown(&chat, &id, cx), (0, 1), "started");
            chat.state.update(cx, |state, _| {
                let row = state.user_echo(&id, "p".into(), "and this".into(), 2);
                state.apply_transcript(vec![before, row]);
            });
            assert_eq!(shown(&chat, &id, cx), (0, 1), "in the transcript");
            chat.records = vec![sent(&id, "finished", None, 8)];
            chat.say(cx);
            assert_eq!(shown(&chat, &id, cx), (0, 1), "finished");
        }
    }

    /// Messages that leave the queue in one update stand in the chat in the
    /// queue's order, each once, and keep that order while the transcript
    /// brings them one by one or a copy of it has none of them again.
    #[gpui::test]
    fn messages_released_together_keep_their_order_in_the_chat(cx: &mut gpui::TestAppContext) {
        let shown = |chat: &Chat, cx: &mut gpui::TestAppContext| {
            chat.state.read_with(cx, |state, _| {
                assert!(state.queue.is_empty(), "nothing waits any more");
                let entries = state.transcript.iter().chain(state.pending_echoes());
                let entries = entries.map(|entry| entry.id.clone());
                entries.collect::<Vec<_>>()
            })
        };
        let mut chat = Chat::new(cx);
        let entry = |chat: &Chat, id: &str, at: i64, cx: &mut gpui::TestAppContext| {
            chat.state
                .read_with(cx, |s, _| s.user_echo(id, "p".into(), "Hi".into(), at))
        };
        let earlier = entry(&chat, "earlier", 1, cx);
        let first = entry(&chat, "first", 2, cx);
        let second = entry(&chat, "second", 3, cx);
        let show = |chat: &Chat, entries: Vec<_>, cx: &mut gpui::TestAppContext| {
            chat.state
                .update(cx, |state, _| state.apply_transcript(entries));
        };
        show(&chat, vec![earlier.clone()], cx);
        // Written second, moved up to go first.
        chat.records = vec![
            sent("second", "held", Some(2), 1),
            sent("first", "held", Some(1), 2),
        ];
        chat.say(cx);
        let queued = chat.state.read_with(cx, |state, _| {
            state
                .queue
                .iter()
                .map(|row| row.id.clone())
                .collect::<Vec<_>>()
        });
        assert_eq!(queued, ["first", "second"]);
        // Both go in one update; `second` joins the turn `first` starts.
        chat.records = vec![
            sent("second", "delivered", None, 3),
            sent("first", "started", None, 4),
        ];
        chat.say(cx);
        assert_eq!(shown(&chat, cx), ["earlier", "first", "second"], "released");
        show(&chat, vec![earlier.clone(), first.clone()], cx);
        assert_eq!(shown(&chat, cx), ["earlier", "first", "second"], "one came");
        show(&chat, vec![earlier.clone()], cx);
        assert_eq!(
            shown(&chat, cx),
            ["earlier", "first", "second"],
            "older copy"
        );
        show(&chat, vec![earlier, first, second], cx);
        assert_eq!(
            shown(&chat, cx),
            ["earlier", "first", "second"],
            "both came"
        );
        chat.say(cx);
        assert_eq!(
            shown(&chat, cx),
            ["earlier", "first", "second"],
            "read again"
        );
    }

    /// Send next, Move and Edit name the revision of the record the row was
    /// read from: the newest one, never one kept from an earlier read.
    #[gpui::test]
    fn a_queue_verb_names_the_revision_of_its_record(cx: &mut gpui::TestAppContext) {
        let mut chat = Chat::new(cx);
        open(&chat, cx);
        chat.records = vec![
            sent("first", "held", Some(1), 4),
            sent("second", "held", Some(2), 5),
        ];
        // An older app queued them under ids of its own: an act still names
        // the message.
        chat.records[0]["queueId"] = json!("queue-first");
        chat.records[1]["queueId"] = json!("queue-second");
        chat.say(cx);
        chat.records[0] = sent("first", "held", Some(1), 7);
        chat.records[0]["queueId"] = json!("queue-first");
        chat.say(cx);
        chat.composer.read_with(cx, |c, _| {
            assert_eq!(c.cloud_queue_record("first").unwrap().revision, 7);
            assert!(c.cloud_queue_record("running").is_none());
        });
        let receipt = |revision: i64| {
            let receipt =
                json!({"messageId":"first","state":"held","attempt":1,"revision":revision});
            json!({ "receipt": receipt })
        };
        chat.composer
            .update(cx, |c, cx| c.send_queued_now("first".into(), cx));
        let act = chat.asked(methods::ACT_ON_MESSAGE, cx);
        assert_eq!(act["params"]["messageId"], "first");
        assert_eq!(
            act["params"]["act"],
            json!({"verb":"join-turn","revision":7})
        );
        chat.answer(&act, receipt(8), cx);
        chat.composer.update(cx, |c, cx| c.move_queued(1, 0, cx));
        let act = chat.asked(methods::ACT_ON_MESSAGE, cx);
        assert_eq!(act["params"]["messageId"], "second");
        assert_eq!(
            act["params"]["act"],
            json!({"verb":"move","toIndex":0,"revision":5})
        );
        chat.answer(&act, receipt(9), cx);
        // An edit starts from the record and takes no lease.
        chat.records = vec![sent("first", "held", Some(1), 12)];
        chat.say(cx);
        chat.composer
            .update(cx, |c, cx| c.begin_queue_edit("first".into(), cx));
        while chat.next(cx).is_some() {}
        chat.composer.update(cx, |c, cx| {
            assert_eq!(c.editing_queued.as_deref(), Some("first"));
            assert_eq!(c.input.read(cx).text(), "first");
            c.input
                .update(cx, |input, cx| input.set_text("first, edited", cx));
            assert!(c.commit_queue_edit(cx));
        });
        let asked: Vec<Value> = std::iter::from_fn(|| chat.next(cx)).collect();
        let [act] = &asked[..] else {
            panic!("one act and no lease: {asked:?}");
        };
        assert_eq!(act["method"], methods::ACT_ON_MESSAGE);
        assert_eq!(act["params"]["act"]["verb"], "edit");
        assert_eq!(act["params"]["act"]["revision"], 12);
        assert_eq!(act["params"]["act"]["content"]["text"], "first, edited");
    }

    /// The queue leaves out what nobody wrote, by its origin alone: neither
    /// its id nor its words decide.
    #[gpui::test]
    fn the_queue_leaves_out_what_nobody_wrote(cx: &mut gpui::TestAppContext) {
        use zuse_protocol::messages::origin;
        let header =
            "[Message from Intern {\"internId\":\"i\",\"chatId\":\"c\",\"name\":\"Audit\"}]\n\n";
        let mut chat = Chat::new(cx);
        let waits = |id: &str, place: i64, origin: Option<&str>, text: &str| {
            let mut record = sent(id, "held", Some(place), place);
            record["input"]["text"] = json!(text);
            if let Some(origin) = origin {
                record["origin"] = json!(origin);
            }
            record
        };
        chat.records = vec![
            waits("a", 1, Some(origin::REPORT), "a report"),
            waits("b", 2, Some(origin::OWN_THREAD), "a follow-up"),
            waits("c", 3, Some(origin::SELF_STARTED), "a check-in"),
            waits("d", 4, Some(origin::APP), "typed"),
            waits(
                "e",
                5,
                Some(origin::THREAD),
                &format!("{header}another agent"),
            ),
            waits("f", 6, Some("a-later-origin"), "unknown"),
            waits("g", 7, None, "from an older server"),
        ];
        chat.say(cx);
        let ids = chat.state.read_with(cx, |state, _| {
            let ids = state.queue.iter().map(|row| row.id.clone());
            ids.collect::<Vec<_>>()
        });
        assert_eq!(ids, ["d", "e", "f", "g"]);
    }

    /// The server counts a hidden report too: a move names its place for the
    /// row that is shown there. The first in line says why they all wait, also
    /// when it is not listed.
    #[gpui::test]
    fn a_hidden_report_keeps_its_place_in_the_line(cx: &mut gpui::TestAppContext) {
        let mut chat = Chat::new(cx);
        open(&chat, cx);
        let mut first = sent("zapper-report-1", "held", Some(1), 1);
        let mut between = sent("zapper-report-2", "held", Some(3), 3);
        for report in [&mut first, &mut between] {
            report["origin"] = json!("report");
        }
        first["heldReason"] = json!(held::COMPUTER_ASLEEP);
        chat.records = vec![
            first,
            sent("one", "held", Some(2), 2),
            between,
            sent("two", "held", Some(4), 4),
        ];
        chat.say(cx);
        assert_eq!(chat.queued(cx), ["one", "two"]);
        let hold = chat.composer.read_with(cx, |c, _| c.cloud_queue_hold());
        assert_eq!(hold, Some("Waiting: sends when the computer wakes"));
        while chat.next(cx).is_some() {}
        chat.composer.update(cx, |c, cx| c.move_queued(0, 1, cx));
        let act = chat.asked(methods::ACT_ON_MESSAGE, cx);
        assert_eq!(act["params"]["messageId"], "one");
        assert_eq!(act["params"]["act"]["toIndex"], 3);
    }

    /// Send the one waiting message now, held for `reason`: the acts asked.
    fn sent_now(reason: &str, files: Value, cx: &mut gpui::TestAppContext) -> Vec<Value> {
        let mut chat = Chat::new(cx);
        open(&chat, cx);
        let mut waits = sent("and this", "held", Some(1), 3);
        waits["heldReason"] = json!(reason);
        waits["input"]["computerFiles"] = files;
        chat.records = vec![sent("running", "started", None, 1), waits];
        chat.say(cx);
        while chat.next(cx).is_some() {}
        chat.composer
            .update(cx, |c, cx| c.activate_latest_queued(cx));
        std::iter::from_fn(|| chat.next(cx))
            .filter(|asked| asked["method"] == methods::ACT_ON_MESSAGE)
            .map(|asked| json!([asked["params"]["messageId"], asked["params"]["act"]]))
            .collect()
    }

    /// Sending a waiting message now is one act that joins the running turn,
    /// with a file or without: never one that stops it.
    #[gpui::test]
    fn a_waiting_message_sent_now_joins_the_turn(cx: &mut gpui::TestAppContext) {
        let joins = [json!(["and this", {"verb":"join-turn","revision":3}])];
        for files in [json!([]), json!(["/data/uploads/shot.png"])] {
            assert_eq!(sent_now(held::TURN_RUNNING, files, cx), joins);
        }
    }

    /// An older app has it open for editing: the act wins, so the row's
    /// button works.
    #[gpui::test]
    fn a_message_being_edited_elsewhere_can_be_sent_now(cx: &mut gpui::TestAppContext) {
        let joins = [json!(["and this", {"verb":"join-turn","revision":3}])];
        assert_eq!(sent_now(held::BEING_EDITED, json!([]), cx), joins);
    }

    /// A message the server placed to run waits for its computer as the
    /// chat's working line alone: no queue row, so no Edit and no Remove,
    /// whatever position its record carries.
    #[gpui::test]
    fn a_message_about_to_run_is_no_queue_row_while_its_computer_wakes(
        cx: &mut gpui::TestAppContext,
    ) {
        let mut chat = Chat::new(cx);
        let mut asleep = sent("sent to a sleeping computer", "held", Some(1), 1);
        asleep["heldReason"] = json!(held::COMPUTER_ASLEEP);
        asleep["intent"] = json!("run");
        chat.records = vec![asleep, sent("queued behind it", "held", Some(2), 2)];
        chat.say(cx);
        assert_eq!(chat.queued(cx), ["queued behind it"]);
        chat.composer.update(cx, |c, cx| {
            let id = "sent to a sleeping computer";
            assert!(c.cloud_queue_record(id).is_none());
            assert!(c.cloud_queue_record("queued behind it").is_some());
            assert_eq!(c.cloud_queue_hold(), None);
            c.begin_queue_edit(id.into(), cx);
            assert!(c.editing_queued.is_none());
            let thinking = crate::turn_activity::cloud::command(c.cloud_records(), &[]);
            assert!(thinking.is_some_and(|report| report.busy));
        });
        // The same wait with nothing behind it: an empty queue.
        chat.records.pop();
        chat.say(cx);
        assert!(chat.queued(cx).is_empty());
    }

    /// The queue is paused when the read says so and only then: with nothing
    /// waiting, and never because a record still reads held for a pause.
    /// The header names a hold the rows can't show.
    #[gpui::test]
    fn the_queue_is_paused_by_the_read_and_says_why_the_server_holds_it(
        cx: &mut gpui::TestAppContext,
    ) {
        let mut chat = Chat::new(cx);
        let paused = |chat: &Chat, cx: &mut gpui::TestAppContext| {
            chat.state
                .read_with(cx, |state, _| state.selected_queue_paused())
        };
        let hold = |chat: &Chat, cx: &mut gpui::TestAppContext| {
            chat.composer.read_with(cx, |c, _| c.cloud_queue_hold())
        };
        chat.paused = true;
        chat.say(cx);
        assert!(paused(&chat, cx), "paused with an empty queue");
        chat.records = vec![
            sent("first", "held", Some(1), 1),
            sent("second", "held", Some(2), 2),
        ];
        chat.say(cx);
        assert!(paused(&chat, cx));
        assert_eq!(hold(&chat, cx), None);
        // Resumed: a record that still says a person paused it changes nothing.
        chat.paused = false;
        chat.records[0]["heldReason"] = json!(held::PAUSED_BY_PERSON);
        chat.say(cx);
        assert!(!paused(&chat, cx));
        chat.records[0]["heldReason"] = json!(held::COMPUTER_ASLEEP);
        chat.records[1]["heldReason"] = json!(held::EARLIER_MESSAGE);
        chat.say(cx);
        assert!(!paused(&chat, cx));
        assert_eq!(
            hold(&chat, cx),
            Some("Waiting: sends when the computer wakes")
        );
        // Only the first message's reason is the queue's.
        chat.records[0]["heldReason"] = json!(held::TURN_RUNNING);
        chat.records[1]["heldReason"] = json!(held::COMPUTER_ASLEEP);
        chat.say(cx);
        assert_eq!(hold(&chat, cx), None);
    }

    #[test]
    fn only_a_hold_the_rows_cannot_show_is_named_in_the_header() {
        assert!(hold_wording(held::COMPUTER_ASLEEP).is_some());
        // A hold a person must act on is the held notice's, with its code and
        // reference; the header never says a second, shorter version of it.
        assert!(crate::turn_activity::cloud::held_needs_notice(
            held::PLAN_OR_CREDITS_NEEDED
        ));
        assert_eq!(hold_wording(held::PLAN_OR_CREDITS_NEEDED), None);
        for everyday in [held::TURN_RUNNING, held::EARLIER_MESSAGE, "a-new-reason"] {
            assert_eq!(hold_wording(everyday), None);
        }
    }
}
