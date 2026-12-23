use super::*;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender};
use std::prelude::v1::test;
use zuse_protocol::presentation::QueueAction;

/// Every call a cloud conversation made before the three message calls.
const OLD: [&str; 13] = [
    methods::CLOUD_TASK_COMMAND,
    methods::CLOUD_RPC,
    methods::QUEUE_MESSAGE,
    methods::QUEUE_COMMAND,
    methods::WATCH_QUEUE,
    methods::BEGIN_QUEUED_MESSAGE_EDIT,
    methods::RENEW_QUEUED_MESSAGE_EDIT,
    methods::FINISH_QUEUED_MESSAGE_EDIT,
    methods::UPDATE_QUEUED_MESSAGE,
    methods::MOVE_QUEUED_MESSAGE,
    methods::SEND_QUEUED_MESSAGE_NOW,
    methods::STEER_QUEUED_MESSAGE_NOW,
    methods::REMOVE_QUEUED_MESSAGE,
];

struct Fixture {
    window: gpui::WindowHandle<WorkspaceView>,
    requests: UnboundedReceiver<Value>,
    _events: UnboundedSender<Value>,
    /// Everything the view sent, in order.
    sent: Vec<Value>,
    /// How much of `sent` the helpers have looked at.
    seen: usize,
}
impl Fixture {
    fn drain(&mut self) {
        while let Ok(frame) = self.requests.try_recv() {
            self.sent.push(frame);
        }
    }
    /// The calls of `method` sent since the last look.
    fn calls(&mut self, method: &str) -> Vec<Value> {
        self.drain();
        let calls = self.sent[self.seen..]
            .iter()
            .filter(|frame| frame["method"] == method)
            .cloned()
            .collect();
        self.seen = self.sent.len();
        calls
    }
    fn one(&mut self, method: &str) -> Value {
        let mut calls = self.calls(method);
        assert_eq!(calls.len(), 1, "one {method} call, got {calls:?}");
        calls.remove(0)
    }
    fn reply(&mut self, cx: &mut gpui::TestAppContext, call: &Value, reply: Value) {
        let id = call["id"].as_u64().unwrap();
        self.window
            .update(cx, |view, _, cx| {
                view.receive(json!({"id":id,"ok":reply}), cx)
            })
            .unwrap();
        cx.run_until_parked();
    }
    /// Answer the one records read sent since the last look.
    fn read(&mut self, cx: &mut gpui::TestAppContext, revision: i64, rows: Vec<Value>) -> Value {
        let call = self.one(methods::READ_MESSAGES);
        assert_eq!(call["params"]["sessionId"], "chat");
        self.reply(cx, &call, records(revision, rows));
        call["params"].clone()
    }
    /// Answer the one act sent since the last look with a receipt, and the
    /// read that follows it with `rows`. Returns the act's params.
    fn act(&mut self, cx: &mut gpui::TestAppContext, revision: i64, rows: Vec<Value>) -> Value {
        let call = self.one(methods::ACT_ON_MESSAGE);
        let message = call["params"]["messageId"].as_str().unwrap().to_owned();
        self.reply(cx, &call, receipt(&message, "held", revision));
        self.read(cx, revision, rows);
        call["params"].clone()
    }
    /// Type `text`. The editor takes it once the app has settled.
    fn type_text(&mut self, cx: &mut gpui::TestAppContext, text: &str) {
        self.window
            .update(cx, |view, _, cx| {
                view.input
                    .update(cx, |input, cx| input.set_value(text.into(), cx));
            })
            .unwrap();
        cx.run_until_parked();
    }
    fn press_send(&mut self, cx: &mut gpui::TestAppContext) {
        self.window
            .update(cx, |view, window, cx| {
                view.submit(&crate::Submit, window, cx)
            })
            .unwrap();
        cx.run_until_parked();
    }
    /// Type `text` and press Send. Returns the one `SubmitMessage` call.
    fn send(&mut self, cx: &mut gpui::TestAppContext, text: &str) -> Value {
        self.type_text(cx, text);
        self.press_send(cx);
        self.one(methods::SUBMIT_MESSAGE)
    }
    fn tick(&mut self, cx: &mut gpui::TestAppContext, ticks: u32) {
        for _ in 0..ticks {
            cx.executor().advance_clock(TICK);
            cx.run_until_parked();
        }
    }
    fn nothing_old_was_sent(&mut self) {
        self.drain();
        for frame in &self.sent {
            assert!(
                !OLD.iter().any(|old| frame["method"] == *old),
                "an old call left for a cloud conversation: {frame}"
            );
        }
    }
}

fn records(revision: i64, rows: Vec<Value>) -> Value {
    json!({"records":rows,"revision":revision,"more":false,"settings":{"sessionId":"chat","revision":revision}})
}
fn record(id: &str, state: &str, revision: i64, extra: Value) -> Value {
    let mut row = json!({"messageId":id,"sessionId":"chat","state":state,"attempt":1,"revision":revision,
        "acceptedAt":revision,"input":{"text":format!("text of {id}"),"attachments":[]}});
    for (key, value) in extra.as_object().into_iter().flatten() {
        row[key] = value.clone();
    }
    row
}
fn receipt(id: &str, state: &str, revision: i64) -> Value {
    json!({"receipt":{"messageId":id,"state":state,"attempt":1,"revision":revision}})
}

/// A view on one cloud conversation, `chat`, as the outer cloud view sets
/// its guest view up. Its agent reads new text mid-turn.
fn fixture(cx: &mut gpui::TestAppContext) -> Fixture {
    cx.update(initialize);
    let (requests, rx) = futures::channel::mpsc::unbounded();
    let (events, frames) = futures::channel::mpsc::unbounded();
    let window = cx.add_window(|window, cx| {
        WorkspaceView::new(
            Transport {
                requests,
                events: frames,
            },
            window,
            cx,
        )
    });
    window.update(cx,|view,window,cx|{
        view.connected=true;view.workspace_synced=true;view.connection_epoch=1;view.device_id=Some("viewer".into());view.draft_journal_ready=true;
        view.cloud.guest=true;
        view.cloud.guest_status=json!({"state":"ready","commandDeliveryMode":"server-admitted-v2","commandAdmissionVersion":2,"commandApiAuthorized":true,"taskCommandCanEdit":true});
        let chat=json!({"id":"chat","deviceId":"host","config":{"harness":"grok","model":"chosen-grok","reasoning":"high","modelOptions":{"speed":"fast"},"sandbox":"workspace-write"}});
        view.selected=Some(chat.clone());view.chats=vec![chat];view.begin_transcript(cx);let watch=view.transcript_watch.unwrap();view.receive(json!({"id":watch,"item":{"reset":[]}}),cx);view.model_confirmed=true;
        view.model_host.target=Some("host".into());view.model_host.confirmed=true;
        view.model_host.rows=vec![json!({"id":"grok","installed":true,"supportsSteering":true,"steeringMode":"step-boundary"})];
        view.model=Some("chosen-grok".into());view.reasoning=Some(zuse_protocol::ReasoningLevel::High);view.model_options=serde_json::from_value(json!({"speed":"fast"})).unwrap();view.sandbox=zuse_protocol::SandboxLevel::WorkspaceWrite;
        window.focus(&view.input.read(cx).focus_handle(cx),cx);
    }).unwrap();
    cx.run_until_parked();
    Fixture {
        window,
        requests: rx,
        _events: events,
        sent: vec![],
        seen: 0,
    }
}
fn working(f: &Fixture, cx: &mut gpui::TestAppContext, working: bool) {
    f.window
        .update(cx, |view, _, _| {
            view.sessions = if working {
                vec![json!({"chatId":"chat","status":"working"})]
            } else {
                vec![]
            };
        })
        .unwrap();
}
fn user_messages(view: &WorkspaceView) -> Vec<String> {
    view.messages
        .iter()
        .filter(|entry| entry.role == zuse_model::MessageRole::User)
        .map(|entry| entry.id.clone())
        .collect()
}

#[gpui::test]
fn a_dropped_reply_sends_the_same_bytes_again_and_makes_one_record(cx: &mut gpui::TestAppContext) {
    let mut f = fixture(cx);
    let first = f.send(cx, "Ship it");
    let message = first["params"]["submit"]["messageId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(first["params"]["sessionId"], "chat");
    assert_eq!(first["params"]["submit"]["content"]["text"], "Ship it");
    assert_eq!(first["params"]["submit"]["intent"], "run");
    assert_eq!(
        first["params"]["submit"]["settings"],
        json!({"harness":"grok","model":"chosen-grok","reasoning":"high","modelOptions":{"speed":"fast"},"sandbox":"workspace-write"})
    );
    // The row was saved before the call left.
    let sent_at = f
        .sent
        .iter()
        .position(|frame| frame["id"] == first["id"])
        .unwrap();
    assert!(
        f.sent[..sent_at]
            .iter()
            .any(|frame| frame["ui"] == "saveDrafts"
                && frame["value"]["recovery"]
                    .as_array()
                    .is_some_and(|rows| rows
                        .iter()
                        .any(|row| row["messageId"] == message.as_str()))),
        "the journal holds the message before it is sent"
    );
    // The reply is lost: an error is no answer.
    let id = first["id"].as_u64().unwrap();
    f.window
        .update(cx, |view, _, cx| {
            view.receive(json!({"id":id,"err":"cloud_message_no_answer"}), cx);
            assert_eq!(
                view.input.read(cx).value(cx),
                "",
                "no answer never returns a draft"
            );
            assert!(view.uncertain_drafts.is_empty());
        })
        .unwrap();
    f.tick(cx, 1);
    let second = f.one(methods::SUBMIT_MESSAGE);
    assert_eq!(
        serde_json::to_string(&second["params"]).unwrap(),
        serde_json::to_string(&first["params"]).unwrap(),
        "the same bytes"
    );
    // Now nothing comes back at all: the attempt is given up and sent again.
    f.tick(cx, 45);
    let third = f.one(methods::SUBMIT_MESSAGE);
    assert_eq!(third["params"], first["params"]);
    f.drain();
    assert!(
        f.sent
            .iter()
            .any(|frame| frame["cancel"] == true && frame["id"] == second["id"]),
        "the silent attempt is cancelled"
    );
    f.reply(cx, &third, receipt(&message, "accepted", 5));
    f.window
        .update(cx, |view, _, cx| {
            assert_eq!(user_messages(view), vec![message.clone()]);
            assert_eq!(view.input.read(cx).value(cx), "");
        })
        .unwrap();
    let read = f.read(cx, 6, vec![record(&message, "accepted", 6, json!({}))]);
    assert!(
        read.get("since").is_none(),
        "the first read asks for everything"
    );
    f.window
        .update(cx, |view, _, _| {
            assert_eq!(
                user_messages(view),
                vec![message.clone()],
                "one record, shown once"
            );
        })
        .unwrap();
    f.tick(cx, 30);
    assert!(
        f.calls(methods::SUBMIT_MESSAGE).is_empty(),
        "answered: never sent again"
    );
    f.drain();
    let journal = f
        .sent
        .iter()
        .rev()
        .find(|frame| frame["ui"] == "saveDrafts")
        .unwrap();
    assert_eq!(
        journal["value"]["recovery"],
        json!([]),
        "the row is gone with its receipt"
    );
    f.nothing_old_was_sent();
}

#[gpui::test]
fn a_refusal_or_a_cancelled_receipt_returns_the_draft_and_nothing_else_does(
    cx: &mut gpui::TestAppContext,
) {
    let mut f = fixture(cx);
    f.window
        .update(cx, |view, _, _| {
            view.attachments =
                vec![json!({"path":"/home/zuse/uploads/notes.txt","name":"notes.txt"})];
        })
        .unwrap();
    let call = f.send(cx, "Use the other model");
    assert_eq!(
        call["params"]["submit"]["content"]["computerFiles"],
        json!(["/home/zuse/uploads/notes.txt"])
    );
    f.window
        .update(cx, |view, _, cx| {
            assert_eq!(view.input.read(cx).value(cx), "");
            assert!(view.attachments.is_empty());
        })
        .unwrap();
    f.reply(
        cx,
        &call,
        json!({"refusal":{"reason":"model-not-offered","code":"cloud_task_model_unavailable"}}),
    );
    f.window
        .update(cx, |view, _, cx| {
            assert_eq!(view.input.read(cx).value(cx), "Use the other model");
            assert_eq!(view.attachments.len(), 1, "the draft keeps its files");
            let error = view.error.clone().unwrap();
            assert!(error.contains("model is not offered"), "{error}");
            assert!(error.contains("cloud_task_model_unavailable"), "{error}");
            assert!(
                user_messages(view).is_empty(),
                "a refused message is not shown as sent"
            );
        })
        .unwrap();
    f.tick(cx, 30);
    assert!(
        f.calls(methods::SUBMIT_MESSAGE).is_empty(),
        "a refusal is final"
    );
    // The same draft, sent again, is a new message.
    f.window
        .update(cx, |view, _, _| view.attachments.clear())
        .unwrap();
    let again = f.send(cx, "Use the other model");
    assert_ne!(
        again["params"]["submit"]["messageId"],
        call["params"]["submit"]["messageId"]
    );
    let message = again["params"]["submit"]["messageId"]
        .as_str()
        .unwrap()
        .to_owned();
    f.reply(cx, &again, receipt(&message, "cancelled", 9));
    f.window
        .update(cx, |view, _, cx| {
            assert_eq!(view.input.read(cx).value(cx), "Use the other model");
            assert!(view.error.as_deref().unwrap().contains("cancelled"));
            assert!(user_messages(view).is_empty());
        })
        .unwrap();
    f.nothing_old_was_sent();
}

fn queued(id: &str, revision: i64, position: i64) -> Value {
    record(
        id,
        "held",
        revision,
        json!({"heldReason":"turn-running","position":position}),
    )
}

#[gpui::test]
fn queue_actions_are_acts_with_the_revision_on_screen_and_take_no_lease(
    cx: &mut gpui::TestAppContext,
) {
    let mut f = fixture(cx);
    working(&f, cx, true);
    let rows = || vec![queued("q1", 7, 0), queued("q2", 9, 1)];
    f.window
        .update(cx, |view, _, cx| view.read_cloud_messages(cx))
        .unwrap();
    f.read(cx, 9, rows());
    let on_screen = f
        .window
        .update(cx, |view, _, _| view.queue.clone())
        .unwrap();
    assert_eq!(on_screen.len(), 2);
    assert_eq!(on_screen[0]["id"], "q1");
    assert_eq!(on_screen[0]["revision"], 7);
    assert_eq!(on_screen[1]["id"], "q2");
    assert_eq!(on_screen[1]["revision"], 9);
    let act = |f: &mut Fixture,
               cx: &mut gpui::TestAppContext,
               action: QueueAction,
               row: usize,
               position: Option<usize>| {
        let item = on_screen[row].clone();
        f.window
            .update(cx, |view, _, cx| {
                view.queue_action(action, &item, position, cx)
            })
            .unwrap();
        f.act(cx, 9, rows())
    };
    assert_eq!(
        act(&mut f, cx, QueueAction::Steer, 0, None),
        json!({"sessionId":"chat","messageId":"q1","act":{"verb":"join-turn","revision":7}})
    );
    assert_eq!(
        act(&mut f, cx, QueueAction::SendNow, 0, None),
        json!({"sessionId":"chat","messageId":"q1","act":{"verb":"send-now","revision":7}})
    );
    assert_eq!(
        act(&mut f, cx, QueueAction::Move, 0, Some(1)),
        json!({"sessionId":"chat","messageId":"q1","act":{"verb":"move","toIndex":1,"revision":7}})
    );
    // Remove is a cancel; nothing comes back to the composer.
    assert_eq!(
        act(&mut f, cx, QueueAction::Remove, 1, None),
        json!({"sessionId":"chat","messageId":"q2","act":{"verb":"cancel","revision":9}})
    );
    f.window
        .update(cx, |view, _, cx| {
            assert_eq!(view.input.read(cx).value(cx), "")
        })
        .unwrap();

    // Edit: the composer opens on the record's text with no call at all, and
    // saving is one act guarded by the revision the person saw.
    f.type_text(cx, "my own draft");
    f.drain();
    f.seen = f.sent.len();
    f.window
        .update(cx, |view, _, cx| {
            view.begin_queue_edit(on_screen[1].clone(), cx)
        })
        .unwrap();
    cx.run_until_parked();
    f.drain();
    assert!(
        !f.sent[f.seen..]
            .iter()
            .any(|frame| frame["method"].is_string()),
        "opening an edit makes no call: {:?}",
        &f.sent[f.seen..]
    );
    f.window
        .update(cx, |view, _, cx| {
            assert_eq!(view.input.read(cx).value(cx), "text of q2")
        })
        .unwrap();
    f.type_text(cx, "edited q2");
    f.window
        .update(cx, |view, _, cx| view.commit_queue_edit(cx))
        .unwrap();
    cx.run_until_parked();
    let edit = f.act(cx, 10, rows());
    assert_eq!(edit["messageId"], "q2");
    assert_eq!(edit["act"]["verb"], "edit");
    assert_eq!(edit["act"]["revision"], 9);
    assert_eq!(edit["act"]["content"]["text"], "edited q2");
    f.window
        .update(cx, |view, _, cx| {
            assert!(view.queue_edit.is_none());
            assert_eq!(
                view.input.read(cx).value(cx),
                "my own draft",
                "the person's own draft is back"
            );
        })
        .unwrap();

    // A stale edit is refused: the text is kept as a copy, never lost.
    f.window
        .update(cx, |view, _, cx| {
            view.begin_queue_edit(on_screen[0].clone(), cx)
        })
        .unwrap();
    f.type_text(cx, "edited q1");
    f.window
        .update(cx, |view, _, cx| view.commit_queue_edit(cx))
        .unwrap();
    cx.run_until_parked();
    let stale = f.one(methods::ACT_ON_MESSAGE);
    assert_eq!(stale["params"]["act"]["revision"], 7);
    f.reply(
        cx,
        &stale,
        json!({"refusal":{"reason":"message-changed","code":"cloud_message_changed"}}),
    );
    f.read(cx, 11, rows());
    f.window
        .update(cx, |view, _, cx| {
            assert!(view.queue_edit.is_none());
            assert!(view.error.as_deref().unwrap().contains("changed"));
            assert!(
                view.uncertain_drafts
                    .iter()
                    .any(|draft| draft.text == "edited q1")
            );
            assert_eq!(view.input.read(cx).value(cx), "my own draft");
        })
        .unwrap();

    // Cancelling an edit is local: nothing was taken on the server.
    f.calls(methods::ACT_ON_MESSAGE);
    f.window
        .update(cx, |view, _, cx| {
            view.begin_queue_edit(on_screen[0].clone(), cx)
        })
        .unwrap();
    cx.run_until_parked();
    f.window
        .update(cx, |view, _, cx| {
            assert_eq!(view.input.read(cx).value(cx), "text of q1");
            view.cancel_queue_edit(cx);
            assert!(view.queue_edit.is_none());
        })
        .unwrap();
    cx.run_until_parked();
    f.window
        .update(cx, |view, _, cx| {
            assert_eq!(view.input.read(cx).value(cx), "my own draft")
        })
        .unwrap();
    f.drain();
    assert!(
        !f.sent[f.seen..]
            .iter()
            .any(|frame| frame["method"] == methods::ACT_ON_MESSAGE),
        "leaving an edit is no act"
    );
    f.nothing_old_was_sent();
}

#[gpui::test]
fn the_queue_list_and_the_activity_line_follow_the_records(cx: &mut gpui::TestAppContext) {
    let mut f = fixture(cx);
    f.window
        .update(cx, |view, _, cx| view.read_cloud_messages(cx))
        .unwrap();
    f.read(
        cx,
        20,
        vec![
            record("done", "finished", 3, json!({})),
            record("running", "started", 12, json!({})),
            queued("next", 15, 0),
            queued("last", 20, 1),
        ],
    );
    let line = |f: &Fixture, cx: &mut gpui::TestAppContext| {
        f.window
            .update(cx, |view, _, _| {
                let progress = view.cloud_preparation_progress();
                (progress.visible, progress.title)
            })
            .unwrap()
    };
    let queue = |f: &Fixture, cx: &mut gpui::TestAppContext| {
        f.window
            .update(cx, |view, _, _| {
                view.queue
                    .iter()
                    .map(|row| row["id"].as_str().unwrap().to_owned())
                    .collect::<Vec<_>>()
            })
            .unwrap()
    };
    assert_eq!(queue(&f, cx), ["next", "last"]);
    assert_eq!(line(&f, cx), (true, "Agent working…".to_owned()));
    f.window
        .update(cx, |view, _, _| {
            assert_eq!(
                user_messages(view),
                ["running"],
                "a message the transcript does not hold yet is shown from its record; one that waits is in the queue list; a finished one is the transcript's"
            );
        })
        .unwrap();

    // While a record is on its way the records are read again, since the
    // last revision.
    f.tick(cx, 4);
    let read = f.read(
        cx,
        24,
        vec![
            record("running", "finished", 22, json!({})),
            record("next", "delivered", 24, json!({})),
        ],
    );
    assert_eq!(read["since"], 20);
    assert_eq!(queue(&f, cx), ["last"]);
    assert_eq!(line(&f, cx), (true, "Starting agent turn…".to_owned()));

    // One that ended badly offers Retry and Dismiss, each an act.
    f.tick(cx, 4);
    let read = f.read(
        cx,
        30,
        vec![
            record(
                "next",
                "interrupted",
                28,
                json!({"noticeOpen":true,"canRetry":true}),
            ),
            record("last", "cancelled", 30, json!({})),
        ],
    );
    assert_eq!(read["since"], 24);
    assert!(queue(&f, cx).is_empty());
    assert!(!line(&f, cx).0, "nothing is on its way");
    f.tick(cx, 20);
    assert!(
        f.calls(methods::READ_MESSAGES).is_empty(),
        "nothing on its way: no poll"
    );
    f.window
        .update(cx, |view, _, cx| view.retry_cloud_message("next", cx))
        .unwrap();
    assert_eq!(
        f.act(cx, 31, vec![record("next", "accepted", 31, json!({}))]),
        json!({"sessionId":"chat","messageId":"next","act":{"verb":"retry"}})
    );
    assert_eq!(line(&f, cx), (true, "Waiting for agent…".to_owned()));
    // Nothing changes: the reads go on, less and less often.
    f.tick(cx, 4);
    assert_eq!(f.read(cx, 31, vec![])["since"], 31);
    f.tick(cx, 4);
    assert!(f.calls(methods::READ_MESSAGES).is_empty());
    f.tick(cx, 2);
    f.read(cx, 31, vec![]);
    f.tick(cx, 8);
    assert!(f.calls(methods::READ_MESSAGES).is_empty());
    f.tick(cx, 1);
    f.read(
        cx,
        33,
        vec![record("next", "failed", 33, json!({"noticeOpen":true}))],
    );
    f.window
        .update(cx, |view, _, cx| view.dismiss_cloud_message("next", cx))
        .unwrap();
    assert_eq!(
        f.act(
            cx,
            34,
            vec![record("next", "failed", 34, json!({"noticeOpen":false}))]
        ),
        json!({"sessionId":"chat","messageId":"next","act":{"verb":"dismiss"}})
    );
    f.nothing_old_was_sent();
}

#[gpui::test]
fn records_never_enter_the_transcripts_own_indices_or_show_a_message_twice(
    cx: &mut gpui::TestAppContext,
) {
    let mut f = fixture(cx);
    f.window
        .update(cx, |view, _, cx| {
            view.messages=serde_json::from_value(json!([{"id":"a","role":"user","parts":[{"id":"canonical","kind":"text","text":"canonical wins"}],"createdAt":1,"deviceId":"runtime"}])).unwrap();
            view.read_cloud_messages(cx);
        })
        .unwrap();
    f.read(
        cx,
        2,
        vec![
            record("a", "started", 1, json!({})),
            record("b", "accepted", 2, json!({})),
        ],
    );
    f.window.update(cx,|view,_,_|{
        assert_eq!(view.messages.len(),2);
        assert!(matches!(&view.messages[0].parts[0],zuse_model::MessagePart::Text{text,..} if text=="canonical wins"));
        view.show_cloud_records();assert_eq!(view.messages.len(),2);
        view.clear_cloud_record_overlay();assert_eq!(view.messages.len(),1,"the transcript's indices hold only what the computer wrote");
        let canonical:SessionMessageEntry=serde_json::from_value(json!({"id":"b","role":"user","parts":[{"id":"canonical-b","kind":"text","text":"guest b"}],"createdAt":2,"deviceId":"runtime"})).unwrap();
        view.messages.push(canonical);
        view.show_cloud_records();assert_eq!(view.messages.len(),2);
        view.clear_cloud_record_overlay();assert_eq!(view.messages.len(),2,"the computer's row supersedes the one shown from the record");
        assert!(matches!(&view.messages[1].parts[0],zuse_model::MessagePart::Text{text,..} if text=="guest b"));
    }).unwrap();
}

#[gpui::test]
fn a_message_to_an_intern_mid_turn_joins_the_turn_whatever_it_carries(
    cx: &mut gpui::TestAppContext,
) {
    let mut f = fixture(cx);
    let mut revision = 0;
    // Send, and let the server finish the message at once.
    let mut intent = |f: &mut Fixture, cx: &mut gpui::TestAppContext, text: &str| {
        let call = f.send(cx, text);
        let message = call["params"]["submit"]["messageId"]
            .as_str()
            .unwrap()
            .to_owned();
        revision += 1;
        f.reply(cx, &call, receipt(&message, "accepted", revision));
        f.read(
            cx,
            revision,
            vec![record(&message, "finished", revision, json!({}))],
        );
        f.window
            .update(cx, |view, _, cx| {
                assert_eq!(view.input.read(cx).value(cx), "");
                assert!(view.error.is_none(), "{:?}", view.error);
            })
            .unwrap();
        call["params"]["submit"]["intent"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let file = |f: &Fixture, cx: &mut gpui::TestAppContext| {
        f.window
            .update(cx, |view, _, _| {
                view.attachments = vec![json!({"path":"/home/zuse/uploads/a.txt","name":"a.txt"})];
            })
            .unwrap();
    };
    let model = |f: &Fixture, cx: &mut gpui::TestAppContext, model: &str| {
        f.window
            .update(cx, |view, _, _| view.model = Some(model.into()))
            .unwrap();
    };
    assert_eq!(intent(&mut f, cx, "idle"), "run");
    working(&f, cx, true);
    assert_eq!(intent(&mut f, cx, "text while a turn runs"), "join-turn");
    file(&f, cx);
    assert_eq!(intent(&mut f, cx, "a file needs its own turn"), "queue");
    model(&f, cx, "another-grok");
    assert_eq!(
        intent(&mut f, cx, "new settings need their own turn"),
        "queue"
    );

    // The same conversation is an Intern's: always into the running turn.
    f.window.update(cx,|view,_,_|{
        view.interns.items=vec![serde_json::from_value(json!({"id":"intern","revision":1,"status":"active","coordinatorChatId":"chat","previousCoordinatorChats":[],"workers":[],"decisions":[],
            "config":{"name":"Scout","purpose":"Watch the build","homeDeviceId":"host","repositories":[],"coordinatorModel":{"harness":"grok","model":"chosen-grok"},"workerDeviceId":"host","maxConcurrentWorkers":1,"maxFollowups":1}})).unwrap()];
        assert!(view.selected_intern().is_some());
    }).unwrap();
    assert_eq!(
        intent(&mut f, cx, "new settings, to an Intern"),
        "join-turn"
    );
    file(&f, cx);
    assert_eq!(intent(&mut f, cx, "a file, to an Intern"), "join-turn");
    working(&f, cx, false);
    assert_eq!(intent(&mut f, cx, "an idle Intern"), "run");
    f.nothing_old_was_sent();
}

#[gpui::test]
fn messages_of_one_conversation_go_one_at_a_time_in_order(cx: &mut gpui::TestAppContext) {
    let mut f = fixture(cx);
    let first = f.send(cx, "one");
    f.type_text(cx, "two");
    f.press_send(cx);
    f.window
        .update(cx, |view, _, cx| {
            assert_eq!(
                view.input.read(cx).value(cx),
                "",
                "saved, not left in the composer"
            )
        })
        .unwrap();
    f.tick(cx, 6);
    assert!(
        f.calls(methods::SUBMIT_MESSAGE).is_empty(),
        "the second waits for the first one's answer"
    );
    let message = first["params"]["submit"]["messageId"]
        .as_str()
        .unwrap()
        .to_owned();
    f.reply(cx, &first, receipt(&message, "accepted", 1));
    let second = f.one(methods::SUBMIT_MESSAGE);
    assert_eq!(second["params"]["submit"]["content"]["text"], "two");
    f.nothing_old_was_sent();
}

#[gpui::test]
fn a_cloud_conversation_reads_its_records_and_never_sends_an_old_call(
    cx: &mut gpui::TestAppContext,
) {
    let mut f = fixture(cx);
    f.window
        .update(cx, |view, _, cx| view.read_cloud_messages(cx))
        .unwrap();
    f.read(cx, 4, vec![queued("q1", 4, 0)]);
    // A session's status changed: the records are read again.
    f.window
        .update(cx, |view, _, cx| {
            let watch = view.call(methods::WATCH_SESSIONS, json!({"delta":true}));
            view.receive(
                json!({"id":watch,"item":[{"chatId":"chat","status":"working"}]}),
                cx,
            );
        })
        .unwrap();
    cx.run_until_parked();
    let read = f.read(cx, 4, vec![]);
    assert_eq!(read["since"], 4);
    f.window
        .update(cx, |view, _, _| {
            assert_eq!(view.queue.len(), 1);
            assert_eq!(view.queue[0]["id"], "q1");
        })
        .unwrap();
    // The computer's state changed (it went to sleep): read again.
    f.window
        .update(cx, |view, _, cx| {
            let mut status = view.cloud.guest_status.clone();
            status["connectionState"] = json!("connected");
            view.set_cloud_guest_status(status.clone(), cx);
            status["state"] = json!("paused");
            view.set_cloud_guest_status(status.clone(), cx);
            status["state"] = json!("ready");
            view.set_cloud_guest_status(status, cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(f.read(cx, 4, vec![])["since"], 4);
    // It changed again while that read was on its way: one more read.
    assert_eq!(f.read(cx, 4, vec![])["since"], 4);
    // Everything a person does with a message, start to end.
    f.window
        .update(cx, |view, _, _| {
            view.attachments = vec![json!({"path":"/home/zuse/uploads/a.txt","name":"a.txt"})];
        })
        .unwrap();
    let call = f.send(cx, "while it works");
    assert_eq!(call["params"]["submit"]["intent"], "queue");
    let message = call["params"]["submit"]["messageId"]
        .as_str()
        .unwrap()
        .to_owned();
    f.reply(cx, &call, receipt(&message, "held", 5));
    f.read(cx, 5, vec![queued(&message, 5, 1)]);
    f.window
        .update(cx, |view, _, cx| {
            assert_eq!(view.queue.len(), 2);
            let row = view.queue[1].clone();
            view.queue_action(QueueAction::Remove, &row, None, cx);
        })
        .unwrap();
    f.act(cx, 6, vec![record(&message, "cancelled", 6, json!({}))]);
    f.window
        .update(cx, |view, _, cx| {
            assert_eq!(view.queue.len(), 1);
            let row = view.queue[0].clone();
            view.begin_queue_edit(row, cx);
        })
        .unwrap();
    f.type_text(cx, "q1, edited");
    f.window
        .update(cx, |view, _, cx| view.commit_queue_edit(cx))
        .unwrap();
    cx.run_until_parked();
    f.act(cx, 7, vec![queued("q1", 7, 0)]);
    f.tick(cx, 4);
    f.read(cx, 7, vec![]);
    // Opening the conversation reads its records; there is no queue watch.
    f.window
        .update(cx, |view, _, cx| {
            let chat = view.selected.clone().unwrap();
            assert!(view.select(chat, cx));
        })
        .unwrap();
    cx.run_until_parked();
    assert!(!f.calls(methods::READ_MESSAGES).is_empty());
    f.nothing_old_was_sent();
}

fn history() -> Value {
    json!({"accountId":"owner","workspace":{"workspaceId":"workspace","state":"paused"},
        "head":{"schemaVersion":1,"payloadFormat":"zuse-cloud-admission-v1",
        "workspaceId":"workspace","sessionId":"initial","runtimeGeneration":1,
        "cursor":{"epoch":"epoch","version":1},
        "chat":{"id":"initial","deviceId":"runtime","archived":false,
            "createdAt":"2026-01-01T00:00:00Z","threadId":"thread"},
        "conversations":[],"transcript":{"reset":[]},"queue":[],"queuePaused":false}})
}

#[gpui::test]
fn the_outer_view_passes_the_three_calls_through_named_with_the_conversation(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(initialize);
    let (requests, mut outgoing) = futures::channel::mpsc::unbounded();
    let (_events, incoming) = futures::channel::mpsc::unbounded();
    let window = cx.add_window(|window, cx| {
        WorkspaceView::new(
            Transport {
                requests,
                events: incoming,
            },
            window,
            cx,
        )
    });
    let submit = json!({"sessionId":"initial","submit":{"messageId":"m1","content":{"text":"hello","attachments":[]},"intent":"run"}});
    let act = json!({"sessionId":"initial","messageId":"m1","act":{"verb":"cancel"}});
    let read = json!({"sessionId":"initial","since":3});
    let child_ids = window
        .update(cx, |view, window, cx| {
            view.connected = true;
            view.cloud.account = Some("owner".into());
            view.cloud.organization = Some("org-a".into());
            view.cloud.target = Some(json!({"workspaceId":"workspace","chatId":"thread","initialSessionId":"initial",
                "commandDeliveryMode":"server-admitted-v2","commandAdmissionVersion":2,"taskCommandCanEdit":true}));
            view.cloud.head = Some(serde_json::from_value(history()["head"].clone()).unwrap());
            view.cloud.status = json!({"state":"paused"});
            view.prepare_cloud_workspace(window, cx);
            let child = view.cloud.child.clone().unwrap();
            child.update(cx, |child, _| {
                [
                    child.call(methods::SUBMIT_MESSAGE, submit.clone()),
                    child.call(methods::ACT_ON_MESSAGE, act.clone()),
                    child.call(methods::READ_MESSAGES, read.clone()),
                ]
            })
        })
        .unwrap();
    cx.run_until_parked();
    let mut passed = vec![];
    while let Ok(frame) = outgoing.try_recv() {
        assert!(
            !OLD.iter().any(|old| frame["method"] == *old),
            "an old call left for a cloud conversation: {frame}"
        );
        if is_message_call(frame["method"].as_str().unwrap_or_default()) {
            passed.push(frame);
        }
    }
    let named = |mut params: Value| {
        params["workspaceId"] = json!("workspace");
        params["expectedAccountId"] = json!("owner");
        params["expectedOrganizationId"] = json!("org-a");
        params
    };
    assert_eq!(passed.len(), 3, "{passed:?}");
    assert_eq!(passed[0]["method"], methods::SUBMIT_MESSAGE);
    assert_eq!(passed[0]["params"], named(submit));
    assert_eq!(passed[1]["method"], methods::ACT_ON_MESSAGE);
    assert_eq!(passed[1]["params"], named(act));
    assert_eq!(passed[2]["method"], methods::READ_MESSAGES);
    assert_eq!(passed[2]["params"], named(read));
    // Each answer reaches the guest view under its own request id, and so
    // does an error (no answer).
    window
        .update(cx, |view, _, cx| {
            assert!(view.receive_cloud(
                &json!({"id":passed[1]["id"],"err":"cloud_message_no_answer"}),
                cx
            ));
            assert!(view.receive_cloud(&json!({"id":passed[2]["id"],"ok":records(3, vec![])}), cx));
            assert!(
                view.cloud.status_request.is_none(),
                "an act or a read never attaches"
            );
            assert!(view.receive_cloud(
                &json!({"id":passed[0]["id"],"ok":receipt("m1", "held", 4)}),
                cx
            ));
            assert!(view.cloud.forwards.is_empty());
        })
        .unwrap();
    cx.run_until_parked();
    window
        .update(cx, |view, _, cx| {
            let child = view.cloud.child.clone().unwrap();
            for id in child_ids {
                assert!(
                    !child.read(cx).pending.contains_key(&id),
                    "the guest view got its answer"
                );
            }
            assert!(
                view.cloud.status_request.is_some(),
                "the server took a message: the view follows its turn"
            );
        })
        .unwrap();
    let mut attached = vec![];
    while let Ok(frame) = outgoing.try_recv() {
        if frame["method"] == methods::CLOUD_ENVIRONMENT {
            attached.push(frame);
        }
    }
    assert_eq!(attached.len(), 1);
    assert_eq!(
        attached[0]["params"]["interactiveResume"], false,
        "following a turn never resumes the computer by itself"
    );
    window
        .update(cx, |view, window, _| {
            view.close_cloud();
            window.remove_window();
        })
        .unwrap();
    cx.run_until_parked();
}
