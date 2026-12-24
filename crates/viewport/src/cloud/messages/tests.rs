use super::*;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender};
use std::prelude::v1::test;
use zuse_protocol::presentation::{QueueAction, queue_row_details};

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
    /// The journal the view saved last.
    fn journal(&mut self) -> Value {
        self.drain();
        let mut saved = self.sent.iter().rev();
        saved.find(|frame| frame["ui"] == "saveDrafts").unwrap()["value"].clone()
    }
    /// Hand the view the journal its storage holds, as on load.
    fn load(&mut self, cx: &mut gpui::TestAppContext, journal: Value) {
        self.window
            .update(cx, |view, _, cx| {
                view.receive(
                    json!({"browserDrafts":{"deviceId":"viewer","profileScope":null,"journal":journal}}),
                    cx,
                )
            })
            .unwrap();
        cx.run_until_parked();
    }
    /// Press Stop.
    fn stop(&mut self, cx: &mut gpui::TestAppContext) {
        self.window
            .update(cx, |view, _, cx| view.interrupt(cx))
            .unwrap();
        cx.run_until_parked();
    }
    fn composer(&mut self, cx: &mut gpui::TestAppContext) -> String {
        self.window
            .update(cx, |view, _, cx| view.input.read(cx).value(cx))
            .unwrap()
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
    view(cx)
}
/// One more view of the same conversation: a tab loaded again.
fn view(cx: &mut gpui::TestAppContext) -> Fixture {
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
        json!({"heldReason":"turn-running","intent":"queue","position":position}),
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

fn id_of(call: &Value) -> String {
    call["params"]["submit"]["messageId"]
        .as_str()
        .unwrap()
        .to_owned()
}
fn bytes(call: &Value) -> String {
    serde_json::to_string(&call["params"]).unwrap()
}

#[gpui::test]
fn a_view_over_the_same_journal_sends_the_saved_bytes_again_and_makes_one_record(
    cx: &mut gpui::TestAppContext,
) {
    let mut gone = fixture(cx);
    let first = gone.send(cx, "Ship it");
    let message = id_of(&first);
    let journal = gone.journal();
    // The view is dropped mid-send: no answer ever reached it.
    gone.window
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    cx.run_until_parked();

    let mut f = view(cx);
    f.load(cx, journal.clone());
    let second = f.one(methods::SUBMIT_MESSAGE);
    assert_eq!(bytes(&second), bytes(&first), "the same bytes");
    assert_eq!(f.composer(cx), "", "a saved message is no draft");
    f.window
        .update(cx, |view, _, _| {
            assert!(view.uncertain_drafts.is_empty(), "nor a recovered copy");
            assert!(view.connection_notice.is_none());
            assert_eq!(
                user_messages(view),
                vec![message.clone()],
                "it is on its way"
            );
        })
        .unwrap();
    // Still no answer: the same bytes, until there is one.
    let id = second["id"].as_u64().unwrap();
    f.window
        .update(cx, |view, _, cx| {
            view.receive(json!({"id":id,"err":"cloud_message_no_answer"}), cx)
        })
        .unwrap();
    f.tick(cx, 1);
    let third = f.one(methods::SUBMIT_MESSAGE);
    assert_eq!(bytes(&third), bytes(&first));
    // The journal read again while it is sent adds nothing.
    f.load(cx, journal.clone());
    assert!(f.calls(methods::SUBMIT_MESSAGE).is_empty());
    f.reply(cx, &third, receipt(&message, "accepted", 5));
    f.read(cx, 6, vec![record(&message, "accepted", 6, json!({}))]);
    f.window
        .update(cx, |view, _, _| {
            assert_eq!(user_messages(view), vec![message.clone()], "one record");
        })
        .unwrap();
    f.tick(cx, 30);
    assert!(
        f.calls(methods::SUBMIT_MESSAGE).is_empty(),
        "answered: never sent again"
    );
    assert_eq!(f.journal()["recovery"], json!([]));
    f.nothing_old_was_sent();

    // A refusal after the reload returns the draft, as before it.
    let mut refused = view(cx);
    refused.load(cx, journal.clone());
    let call = refused.one(methods::SUBMIT_MESSAGE);
    refused.reply(
        cx,
        &call,
        json!({"refusal":{"reason":"model-not-offered","code":"cloud_task_model_unavailable"}}),
    );
    assert_eq!(refused.composer(cx), "Ship it");
    assert_eq!(refused.journal()["recovery"], json!([]));

    // A row saved before rows carried their bytes is a draft, as it was; so
    // is another tab's copy, which that tab may still be sending.
    let mut older = journal.clone();
    older["recovery"][0]
        .as_object_mut()
        .unwrap()
        .remove("submit");
    let mut copy = journal["recovery"][0].clone();
    copy["text"] = json!("Ship it, said another tab");
    let mut f = view(cx);
    f.window
        .update(cx, |view, _, cx| {
            view.receive(
                json!({"browserDrafts":{"deviceId":"viewer","profileScope":null,"journal":older,"copies":[copy]}}),
                cx,
            );
            // What this view saves of them is a draft for the next load too.
            view.persist_drafts(cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert!(f.calls(methods::SUBMIT_MESSAGE).is_empty());
    f.window
        .update(cx, |view, _, _| {
            let texts = view
                .uncertain_drafts
                .iter()
                .map(|draft| draft.text.as_str());
            assert_eq!(
                texts.collect::<Vec<_>>(),
                ["Ship it", "Ship it, said another tab"]
            );
        })
        .unwrap();
    let saved = f.journal();
    assert_eq!(saved["recovery"].as_array().unwrap().len(), 2);
    assert!(
        saved["recovery"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row.get("submit").is_none()),
        "{saved}"
    );
}

#[gpui::test]
fn a_message_with_no_answer_yet_is_taken_back_once_or_removed_for_good(
    cx: &mut gpui::TestAppContext,
) {
    let mut f = fixture(cx);
    let cancel_of =
        |message: &str| json!({"sessionId":"chat","messageId":message,"act":{"verb":"cancel"}});

    // Remove: a message sent to wait, still without an answer, has its row
    // in the queue list. Removing it is a cancel, and nothing of it is kept.
    working(&f, cx, true);
    f.window
        .update(cx, |view, _, _| {
            view.attachments = vec![json!({"path":"/home/zuse/uploads/a.txt","name":"a.txt"})];
        })
        .unwrap();
    let call = f.send(cx, "For later");
    assert_eq!(call["params"]["submit"]["intent"], "queue");
    let message = id_of(&call);
    let row = f
        .window
        .update(cx, |view, _, _| {
            assert_eq!(view.queue.len(), 1, "{:?}", view.queue);
            view.queue[0].clone()
        })
        .unwrap();
    assert_eq!(row["id"], message.as_str());
    f.window
        .update(cx, |view, _, cx| {
            view.queue_action(QueueAction::Remove, &row, None, cx)
        })
        .unwrap();
    cx.run_until_parked();
    let cancel = f.one(methods::ACT_ON_MESSAGE);
    assert_eq!(cancel["params"], cancel_of(&message));
    // The cancel is saved with the row: a view loaded now goes on with it.
    let mut loaded = view(cx);
    loaded.load(cx, f.journal());
    assert_eq!(
        loaded.one(methods::ACT_ON_MESSAGE)["params"],
        cancel_of(&message)
    );
    assert!(loaded.calls(methods::SUBMIT_MESSAGE).is_empty());
    f.calls(methods::READ_MESSAGES);
    f.reply(cx, &cancel, receipt(&message, "cancelled", 2));
    assert_eq!(f.composer(cx), "", "removed: no draft");
    f.window
        .update(cx, |view, _, _| {
            assert!(view.attachments.is_empty());
            assert!(view.uncertain_drafts.is_empty());
            assert!(view.queue.is_empty());
            assert!(view.error.is_none(), "{:?}", view.error);
        })
        .unwrap();
    assert_eq!(f.journal()["recovery"], json!([]));

    // Stop takes back the newest message that has no answer. One that
    // never left this device is a draft again at once.
    working(&f, cx, false);
    let one = f.send(cx, "one");
    let message = id_of(&one);
    f.type_text(cx, "two");
    f.press_send(cx);
    assert_eq!(f.composer(cx), "");
    f.stop(cx);
    assert_eq!(f.composer(cx), "two");
    assert!(f.calls(methods::ACT_ON_MESSAGE).is_empty());
    // The other may have reached the server: only the server can say.
    f.stop(cx);
    let cancel = f.one(methods::ACT_ON_MESSAGE);
    assert_eq!(cancel["params"], cancel_of(&message));
    f.window
        .update(cx, |view, _, _| {
            assert!(
                view.uncertain_drafts.is_empty(),
                "no answer yet: not a draft yet"
            )
        })
        .unwrap();
    // The cancel has no answer: the same act again, and never the message.
    let id = cancel["id"].as_u64().unwrap();
    f.window
        .update(cx, |view, _, cx| {
            view.receive(json!({"id":id,"err":"cloud_message_no_answer"}), cx)
        })
        .unwrap();
    f.tick(cx, 1);
    let again = f.one(methods::ACT_ON_MESSAGE);
    assert_eq!(bytes(&again), bytes(&cancel));
    // The late answer to the message and the answer to the cancel both say
    // cancelled: the draft returns once.
    f.reply(cx, &one, receipt(&message, "cancelled", 3));
    f.reply(cx, &again, receipt(&message, "cancelled", 3));
    f.window
        .update(cx, |view, _, _| {
            assert_eq!(view.uncertain_drafts.len(), 1, "once");
            assert_eq!(view.uncertain_drafts[0].text, "one");
            assert!(user_messages(view).is_empty());
        })
        .unwrap();
    assert_eq!(f.composer(cx), "two");
    f.tick(cx, 30);
    assert!(f.calls(methods::SUBMIT_MESSAGE).is_empty());
    assert!(f.calls(methods::ACT_ON_MESSAGE).is_empty());
    assert_eq!(f.journal()["recovery"].as_array().unwrap().len(), 1);
    assert!(f.journal()["recovery"][0].get("submit").is_none());
    f.nothing_old_was_sent();
}

#[gpui::test]
fn the_servers_placement_decides_the_queue_and_a_message_held_for_a_person_says_why(
    cx: &mut gpui::TestAppContext,
) {
    let mut f = fixture(cx);
    f.window
        .update(cx, |view, _, cx| view.read_cloud_messages(cx))
        .unwrap();
    let next = |revision: i64, reason: &str| {
        record(
            "next",
            "held",
            revision,
            json!({"heldReason":reason,"intent":"run","acceptedAt":7}),
        )
    };
    f.read(
        cx,
        9,
        vec![
            // Who sent it may be a word this app has never heard of.
            record(
                "running",
                "started",
                1,
                json!({"origin":"a-word-from-later"}),
            ),
            // Placed to wait for the turn: a queue row.
            record(
                "later",
                "held",
                5,
                json!({"heldReason":"turn-running","intent":"queue","position":0}),
            ),
            // Placed to run, and waiting for its computer: about to run.
            next(9, "computer-asleep"),
        ],
    );
    let state = |f: &Fixture, cx: &mut gpui::TestAppContext| {
        f.window
            .update(cx, |view, _, _| {
                (
                    view.queue
                        .iter()
                        .map(|row| row["id"].as_str().unwrap().to_owned())
                        .collect::<Vec<_>>(),
                    view.cloud_awaiting_response(),
                    view.cloud_held_notice(),
                    view.queue_paused,
                )
            })
            .unwrap()
    };
    let (queue, thinking, notice, paused) = state(&f, cx);
    assert_eq!(queue, ["later"], "run is never a queue row");
    assert!(thinking, "a message about to run shows the thinking line");
    assert_eq!(notice, None, "waking a computer needs nobody");
    assert!(!paused);
    f.window
        .update(cx, |view, _, _| {
            assert_eq!(user_messages(view), ["running", "next"]);
        })
        .unwrap();

    // A reason this app has never heard of does not clear by itself as far
    // as it knows: it is said, with the server's word and the reference.
    let reference = zuse_message_trace::ref_of("next");
    f.tick(cx, 4);
    let mut read = records(12, vec![next(12, "phase-of-the-moon")]);
    read["paused"] = json!({});
    let call = f.one(methods::READ_MESSAGES);
    f.reply(cx, &call, read);
    let (queue, _, notice, paused) = state(&f, cx);
    assert_eq!(queue, ["later"]);
    assert!(paused, "the records say the queue is paused");
    let notice = notice.expect("an unknown reason is said");
    assert!(notice.contains("(phase-of-the-moon)"), "{notice}");
    assert!(
        notice.ends_with(&format!("Reference: {reference}")),
        "{notice}"
    );
    assert!(
        f.window
            .update(cx, |view, _, _| view.has_composer_notices())
            .unwrap()
    );

    // A known one is said in the shared table's words.
    f.tick(cx, 4);
    f.read(cx, 13, vec![next(13, "plan-or-credits-needed")]);
    let (_, _, notice, paused) = state(&f, cx);
    assert_eq!(
        notice,
        Some(zuse_message_trace::code::user_text(
            "plan-or-credits-needed",
            "next"
        ))
    );
    assert!(!paused, "absent: not paused");
    // What the queue's own rows say.
    assert_eq!(held_label("turn-running"), None);
    assert_eq!(held_label("being-edited"), None);
    assert_eq!(
        held_label("paused-by-person").as_deref(),
        Some("The queue is paused. (paused-by-person)")
    );
    assert_eq!(
        held_label("phase-of-the-moon").as_deref(),
        Some("Waiting. (phase-of-the-moon)")
    );

    // Stop takes back a message that is about to run: a cancel, and its
    // text is a draft again.
    f.stop(cx);
    let cancel = f.one(methods::ACT_ON_MESSAGE);
    assert_eq!(
        cancel["params"],
        json!({"sessionId":"chat","messageId":"next","act":{"verb":"cancel"}})
    );
    f.reply(cx, &cancel, receipt("next", "cancelled", 14));
    f.read(cx, 14, vec![record("next", "cancelled", 14, json!({}))]);
    assert_eq!(f.composer(cx), "text of next");
    let (queue, _, notice, _) = state(&f, cx);
    assert_eq!(queue, ["later"]);
    assert_eq!(notice, None);
    f.nothing_old_was_sent();
}

/// Sending a waiting message now is one act that joins the running turn,
/// with a file or without: never one that stops it.
#[gpui::test]
fn a_waiting_message_sent_now_joins_the_turn(cx: &mut gpui::TestAppContext) {
    let mut f = fixture(cx);
    working(&f, cx, true);
    for (revision, files, says) in [
        (7, json!([]), "Steer"),
        (8, json!(["/data/uploads/shot.png"]), "Send now"),
    ] {
        let mut row = queued("q1", revision, 0);
        row["input"]["computerFiles"] = files;
        f.window
            .update(cx, |view, _, cx| view.read_cloud_messages(cx))
            .unwrap();
        f.read(cx, revision, vec![row.clone()]);
        f.window
            .update(cx, |view, _, cx| {
                let item = view.queue[0].clone();
                let primary = view.queued_primary_action(&item).unwrap();
                assert_eq!(primary.label(), says);
                assert!(!primary.tooltip().contains("interrupt"));
                view.queue_action(primary.action(), &item, None, cx);
                assert_eq!(view.error, None);
            })
            .unwrap();
        assert_eq!(
            f.act(cx, revision, vec![row]),
            json!({"sessionId":"chat","messageId":"q1","act":{"verb":"join-turn","revision":revision}})
        );
        assert!(f.calls(methods::ACT_ON_MESSAGE).is_empty());
    }
    f.nothing_old_was_sent();
}

/// The computer does not offer the model a message named: it joined the
/// turn on the chat's own. That is said under that message, and the picker
/// shows the model the chat runs with.
#[gpui::test]
fn a_message_that_ran_on_the_chats_model_says_so_and_the_picker_shows_that_model(
    cx: &mut gpui::TestAppContext,
) {
    let sentence = zuse_message_trace::code::SETTINGS_KEPT.text;
    // A word this app has never heard of says the same.
    for word in ["model-not-offered", "phase-of-the-moon"] {
        let mut f = fixture(cx);
        working(&f, cx, true);
        let own = json!({"harness":"grok","model":"own-grok","reasoning":null,"modelOptions":{},"sandbox":"workspace-write"});
        let read = |revision: i64, rows: Vec<Value>| {
            let mut read = records(revision, rows);
            read["settings"]["settings"] = own.clone();
            read
        };
        let call = f.send(cx, "Use the other model");
        assert_eq!(call["params"]["submit"]["settings"]["model"], "chosen-grok");
        let message = call["params"]["submit"]["messageId"]
            .as_str()
            .unwrap()
            .to_owned();
        let mut kept = receipt(&message, "delivered", 5);
        kept["receipt"]["settingsKept"] = json!(word);
        f.reply(cx, &call, kept);
        f.drain();
        let asked = f.sent[f.seen..]
            .iter()
            .rfind(|frame| frame["method"] == methods::READ_MESSAGES)
            .unwrap()
            .clone();
        f.seen = f.sent.len();
        let row = record(&message, "finished", 6, json!({"settingsKept":word}));
        f.reply(
            cx,
            &asked,
            read(6, vec![row, record("other", "finished", 4, json!({}))]),
        );
        f.window
            .update(cx, |view, _, _| {
                assert_eq!(view.cloud_settings_kept(&message), Some(sentence));
                assert_eq!(view.cloud_settings_kept("other"), None);
                assert_eq!(view.model.as_deref(), Some("own-grok"));
                assert_eq!(view.error, None);
                assert_eq!(view.cloud_held_notice(), None);
            })
            .unwrap();
        // The computer's copy of the choice follows, or its next word would
        // bring the refused one back.
        let saved = f
            .sent
            .iter()
            .chain(&{
                let mut later = vec![];
                while let Ok(frame) = f.requests.try_recv() {
                    later.push(frame);
                }
                later
            })
            .filter(|frame| {
                frame["method"] == methods::MUTATE && frame["params"]["op"] == "setChatConfig"
            })
            .map(|frame| frame["params"]["config"]["model"].clone())
            .collect::<Vec<_>>();
        assert_eq!(saved, [json!("own-grok")]);
    }
}

/// An older app has a waiting message open for editing: an act wins over
/// that, so every button of its row works.
#[gpui::test]
fn a_message_that_ended_without_running_stays_where_it_was_sent_with_its_reason(
    cx: &mut gpui::TestAppContext,
) {
    fn history(rows: &[(&str, &str, i64)]) -> Vec<SessionMessageEntry> {
        let entries = rows.iter().map(|(id, role, at)| {
            serde_json::from_value(
                json!({"id":id,"role":role,"createdAt":at,"deviceId":"runtime",
                "parts":[{"id":format!("part of {id}"),"kind":"text","text":id}]}),
            )
            .unwrap()
        });
        entries.collect()
    }
    let lost = |revision: i64, notice: bool| {
        vec![
            record(
                "lost1",
                "interrupted",
                revision,
                json!({"acceptedAt":20,"noticeOpen":notice,"canRetry":notice,"outcomeCode":"runtime_lost",
                    "input":{"text":"text of lost1","attachments":[],"computerFiles":["/home/user/cart.png"]}}),
            ),
            record(
                "lost2",
                "failed",
                revision + 1,
                json!({"acceptedAt":21,"noticeOpen":notice}),
            ),
        ]
    };
    let ids = |view: &WorkspaceView| {
        let ids = view.messages.iter().map(|entry| entry.id.clone());
        ids.collect::<Vec<_>>()
    };
    let turns = [
        ("a", "user", 10),
        ("reply a", "assistant", 11),
        ("b", "user", 30),
        ("reply b", "assistant", 31),
    ];
    // The second view is the first one after a reload, with the notices
    // dismissed: what the person wrote is still there.
    for notice in [true, false] {
        let mut f = fixture(cx);
        f.window
            .update(cx, |view, _, cx| {
                view.messages = history(&turns);
                view.read_cloud_messages(cx);
            })
            .unwrap();
        f.read(cx, 41, lost(40, notice));
        f.window
            .update(cx, |view, _, _| {
                assert_eq!(
                    ids(view),
                    ["a", "reply a", "lost1", "lost2", "b", "reply b"]
                );
                let first = view.cloud_unrun("lost1").unwrap();
                assert_eq!(first.title, "Computer lost this turn");
                let reference = zuse_message_trace::ref_of("lost1");
                assert!(
                    first
                        .next
                        .ends_with(&format!("(runtime_lost) Reference: {reference}")),
                    "{}",
                    first.next
                );
                assert_eq!((first.can_retry, first.can_dismiss), (notice, notice));
                let second = view.cloud_unrun("lost2").unwrap();
                assert!(!second.next.contains("Retry"), "{}", second.next);
                assert!(second.next.contains(&zuse_message_trace::ref_of("lost2")));
                assert_eq!((second.can_retry, second.can_dismiss), (false, notice));
                assert!(view.cloud_unrun("b").is_none());
                assert!(view.cloud_ended_badly().is_none(), "said once, in the chat");
                let zuse_model::MessagePart::Text { text, .. } = &view.messages[2].parts[0] else {
                    panic!("{:?}", view.messages[2]);
                };
                assert!(text.contains("text of lost1") && text.contains("cart.png"));

                // Earlier history is not loaded: it stands there, not on top.
                view.transcript_state.has_more = true;
                view.clear_cloud_record_overlay();
                view.messages = history(&turns[2..]);
                view.show_cloud_records();
                assert_eq!(ids(view), ["b", "reply b"]);
                view.transcript_state.has_more = false;
                view.show_cloud_records();
                assert_eq!(ids(view), ["lost1", "lost2", "b", "reply b"]);

                // The transcript has one of them after all: once.
                view.clear_cloud_record_overlay();
                view.messages = history(&[("a", "user", 10), ("lost2", "user", 21)]);
                view.show_cloud_records();
                assert_eq!(ids(view), ["a", "lost1", "lost2"]);
                assert!(view.cloud_unrun("lost2").is_none());
                assert_eq!(view.cloud_ended_badly().is_some(), notice);
            })
            .unwrap();
        f.nothing_old_was_sent();
    }
}

/// A person's Stop caught a message before the agent read it: it reads as
/// stopped, never as failed or half done, whether or not the transcript has
/// it, and it can be sent again or dismissed.
#[gpui::test]
fn a_message_stopped_before_the_agent_read_it_never_reads_failed(cx: &mut gpui::TestAppContext) {
    let next = "It was stopped before the agent read it. Retry to send it again.";
    let mut f = fixture(cx);
    let stopped = json!({"acceptedAt":20,"noticeOpen":true,"canRetry":true,
        "outcomeCode":"stopped"});
    f.window
        .update(cx, |view, _, cx| view.read_cloud_messages(cx))
        .unwrap();
    f.read(cx, 41, vec![record("caught", "interrupted", 40, stopped)]);
    f.window
        .update(cx, |view, _, _| {
            let under = view.cloud_unrun("caught").unwrap();
            assert_eq!(under.title, "Message stopped");
            assert!(under.next.starts_with(next), "{}", under.next);
            assert!(under.can_retry && under.can_dismiss);

            view.clear_cloud_record_overlay();
            view.messages = vec![
                serde_json::from_value(json!({"id":"caught","role":"user","createdAt":20,
                    "deviceId":"runtime","parts":[]}))
                .unwrap(),
            ];
            view.show_cloud_records();
            assert!(view.cloud_unrun("caught").is_none());
            assert_eq!(
                view.cloud_ended_badly(),
                Some(("caught".to_owned(), ("Message stopped", next), true))
            );
        })
        .unwrap();
}

/// What Interns, their threads and computers send by themselves is no row, no
/// failure and nothing Stop takes back; the server still counts it in line.
#[gpui::test]
fn a_message_nobody_wrote_is_not_shown_as_this_persons(cx: &mut gpui::TestAppContext) {
    let from = |mut row: Value, origin: &str| {
        row["origin"] = json!(origin);
        row
    };
    for origin in ["report", "own-thread", "self-started"] {
        let mut f = fixture(cx);
        working(&f, cx, true);
        let mut first = from(queued("hidden1", 5, 0), origin);
        first["heldReason"] = json!("computer-asleep");
        let ended = |id: &str, more: Value| from(record(id, "failed", 3, more), origin);
        let rows = || {
            vec![
                ended("unrun", json!({"noticeOpen":true,"canRetry":true})),
                ended("ran", json!({"noticeOpen":true,"startedAt":3})),
                first.clone(),
                queued("q1", 7, 1),
                from(queued("hidden2", 8, 2), origin),
                from(queued("q2", 9, 3), "a-later-origin"),
            ]
        };
        f.window
            .update(cx, |view, _, cx| view.read_cloud_messages(cx))
            .unwrap();
        f.read(cx, 9, rows());
        let row = f
            .window
            .update(cx, |view, _, _| {
                let ids: Vec<_> = view.queue.iter().map(|row| row["id"].clone()).collect();
                assert_eq!(ids, ["q1", "q2"], "{origin}");
                // The first in line says why they all wait.
                assert_eq!(view.queue[0]["heldReason"], "computer-asleep");
                assert!(view.cloud_unrun("unrun").is_none(), "{origin}");
                assert!(!view.messages.iter().any(|it| it.id == "unrun"));
                assert!(view.cloud_ended_badly().is_none(), "{origin}");
                view.queue[0].clone()
            })
            .unwrap();
        f.window
            .update(cx, |view, _, cx| {
                view.queue_action(QueueAction::Move, &row, Some(1), cx)
            })
            .unwrap();
        assert_eq!(
            f.act(cx, 9, rows())["act"],
            json!({"verb":"move","toIndex":3,"revision":7})
        );
    }
}

/// Stop never cancels a report that is about to run, nor makes it a draft.
#[gpui::test]
fn stop_takes_back_only_what_this_person_sent(cx: &mut gpui::TestAppContext) {
    for (origin, taken) in [("app", true), ("report", false)] {
        let mut f = fixture(cx);
        f.window
            .update(cx, |view, _, cx| view.read_cloud_messages(cx))
            .unwrap();
        let waits = json!({"heldReason":"computer-asleep","intent":"run","origin":origin});
        f.read(cx, 9, vec![record("next", "held", 9, waits)]);
        f.window
            .update(cx, |view, _, _| {
                assert_eq!(view.cloud_can_take_back(), taken, "{origin}")
            })
            .unwrap();
    }
}

#[gpui::test]
fn a_message_being_edited_elsewhere_takes_every_act(cx: &mut gpui::TestAppContext) {
    let mut f = fixture(cx);
    working(&f, cx, true);
    let mut edited = queued("q1", 7, 0);
    edited["heldReason"] = json!("being-edited");
    let rows = || vec![edited.clone(), queued("q2", 9, 1)];
    f.window
        .update(cx, |view, _, cx| view.read_cloud_messages(cx))
        .unwrap();
    f.read(cx, 9, rows());
    let row = f
        .window
        .update(cx, |view, _, _| view.queue[0].clone())
        .unwrap();
    assert_eq!(queue_row_details(&row).blocked, None);
    let primary = f
        .window
        .update(cx, |view, _, _| view.queued_primary_action(&row))
        .unwrap()
        .expect("Send now is offered");
    for (action, position, act) in [
        (
            primary.action(),
            None,
            json!({"verb":"join-turn","revision":7}),
        ),
        (
            QueueAction::Move,
            Some(1),
            json!({"verb":"move","toIndex":1,"revision":7}),
        ),
        (
            QueueAction::Remove,
            None,
            json!({"verb":"cancel","revision":7}),
        ),
    ] {
        f.window
            .update(cx, |view, _, cx| {
                view.queue_action(action, &row, position, cx)
            })
            .unwrap();
        assert_eq!(f.act(cx, 9, rows())["act"], act);
    }
    f.window
        .update(cx, |view, _, cx| view.begin_queue_edit(row.clone(), cx))
        .unwrap();
    cx.run_until_parked();
    assert_eq!(f.composer(cx), "text of q1");
    f.type_text(cx, "changed");
    f.press_send(cx);
    let edit = f.act(cx, 9, rows());
    assert_eq!(edit["act"]["verb"], "edit");
    assert_eq!(edit["act"]["revision"], 7);
    assert_eq!(edit["act"]["content"]["text"], "changed");
    f.nothing_old_was_sent();
}

#[gpui::test]
fn a_viewer_who_may_not_act_reads_the_records_and_sends_nothing(cx: &mut gpui::TestAppContext) {
    let mut f = fixture(cx);
    f.window
        .update(cx, |view, _, cx| {
            view.cloud.guest_status["commandApiAuthorized"] = json!(false);
            view.cloud.guest_status["taskCommandCanEdit"] = json!(false);
            // Opening the conversation reads its records.
            let chat = view.selected.clone().unwrap();
            assert!(view.select(chat, cx));
        })
        .unwrap();
    cx.run_until_parked();
    f.read(
        cx,
        5,
        vec![
            queued("q1", 5, 0),
            record(
                "next",
                "held",
                4,
                json!({"heldReason":"plan-or-credits-needed","intent":"run"}),
            ),
            record(
                "bad",
                "failed",
                3,
                json!({"noticeOpen":true,"canRetry":true}),
            ),
        ],
    );
    let row = f
        .window
        .update(cx, |view, _, _| {
            assert_eq!(view.queue.len(), 1, "{:?}", view.queue);
            assert_eq!(view.queue[0]["id"], "q1");
            assert!(!view.queue_acts(), "a row to read, with no buttons");
            assert!(view.cloud_held_notice().is_some());
            assert!(view.cloud_unrun("bad").is_some());
            assert!(user_messages(view).contains(&"next".to_owned()));
            view.queue[0].clone()
        })
        .unwrap();
    // Nothing this viewer presses sends anything.
    f.type_text(cx, "hello");
    f.press_send(cx);
    assert_eq!(f.composer(cx), "hello");
    f.window
        .update(cx, |view, _, cx| {
            for (action, position) in [
                (QueueAction::Steer, None),
                (QueueAction::Move, Some(0)),
                (QueueAction::Remove, None),
            ] {
                view.queue_action(action, &row, position, cx);
            }
            view.begin_queue_edit(row.clone(), cx);
            assert!(view.queue_edit.is_none());
            view.pause_cloud_queue(true, cx);
            view.retry_cloud_message("bad", cx);
            view.dismiss_cloud_message("bad", cx);
            view.refresh_queue_snapshot(&view.selected.clone().unwrap(), cx);
        })
        .unwrap();
    cx.run_until_parked();
    // The refresh is a read, and the records are read on while one waits.
    assert_eq!(f.read(cx, 5, vec![])["since"], 5);
    f.tick(cx, 4);
    assert_eq!(f.read(cx, 5, vec![])["since"], 5);
    f.drain();
    for frame in &f.sent {
        let method = frame["method"].as_str().unwrap_or_default();
        assert!(
            method != methods::SUBMIT_MESSAGE && method != methods::ACT_ON_MESSAGE,
            "a viewer who may not act sent {frame}"
        );
    }
    f.nothing_old_was_sent();
}

#[gpui::test]
fn somebody_who_may_only_read_never_wakes_the_computer(cx: &mut gpui::TestAppContext) {
    let mut f = fixture(cx);
    // The saved-history view of a sleeping computer.
    let rights = |f: &Fixture, cx: &mut gpui::TestAppContext, may: Value| {
        f.window
            .update(cx, |view, _, _| {
                view.cloud.cached = true;
                view.cloud.guest_status["state"] = json!("paused");
                view.cloud.guest_status["taskCommandCanEdit"] = may;
                view.error = None;
            })
            .unwrap();
    };
    rights(&f, cx, json!(false));
    f.type_text(cx, "hello");
    f.drain();
    let before = f.sent.len();
    f.press_send(cx);
    f.window
        .update(cx, |view, _, cx| {
            assert_eq!(
                view.error.as_deref(),
                Some("You can read this conversation, but not send to it.")
            );
            // Nor does anything else that would need the computer.
            assert!(!view.require_connection(cx));
            view.set_panel("files", cx);
        })
        .unwrap();
    cx.run_until_parked();
    assert_eq!(f.composer(cx), "hello", "the draft stays");
    f.drain();
    for frame in &f.sent[before..] {
        assert!(
            frame["ui"] == "saveDrafts",
            "somebody who may only read asked for {frame}"
        );
    }
    // Before the server has said what this person may do, Send asks for
    // the computer as it always did: the server refuses whoever may not.
    rights(&f, cx, Value::Null);
    f.press_send(cx);
    f.drain();
    assert!(
        f.sent[before..]
            .iter()
            .any(|frame| frame["ui"] == "resumeCloud" && frame["send"] == true)
    );
    f.nothing_old_was_sent();
}

/// Whatever asks the outer view to connect, it never wakes a computer for
/// somebody who may only read: it attaches to one that runs, and no more.
#[gpui::test]
fn the_outer_view_attaches_without_waking_for_somebody_who_may_only_read(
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
    let mut resumes = |may: Value| {
        window
            .update(cx, |view, _, _| {
                view.connected = true;
                view.cloud.target =
                    Some(json!({"workspaceId":"workspace","taskCommandCanEdit":may}));
                view.cloud.status = json!({"state":"paused"});
                view.connect_cloud();
            })
            .unwrap();
        let mut asked = vec![];
        while let Ok(frame) = outgoing.try_recv() {
            if frame["method"] == methods::CLOUD_ENVIRONMENT {
                asked.push(frame["params"]["interactiveResume"].clone());
            }
        }
        asked
    };
    assert_eq!(resumes(json!(false)), [json!(false)]);
    assert_eq!(resumes(json!(true)), [json!(true)]);
    assert_eq!(resumes(Value::Null), [json!(true)]);
}

#[gpui::test]
fn send_with_no_chat_open_says_so_and_sends_nothing(cx: &mut gpui::TestAppContext) {
    let mut f = fixture(cx);
    f.window
        .update(cx, |view, _, _| view.selected = None)
        .unwrap();
    f.type_text(cx, "hello");
    f.drain();
    let before = f.sent.len();
    f.press_send(cx);
    f.window
        .update(cx, |view, _, _| {
            assert_eq!(
                view.error.as_deref(),
                Some("Open a chat to send a message.")
            );
        })
        .unwrap();
    assert_eq!(f.composer(cx), "hello", "the draft stays");
    f.drain();
    for frame in &f.sent[before..] {
        assert!(frame["ui"] == "saveDrafts", "nothing leaves, but {frame}");
    }
}

#[gpui::test]
fn a_refused_read_is_said_with_its_reason_until_a_read_succeeds(cx: &mut gpui::TestAppContext) {
    let mut f = fixture(cx);
    let open = |f: &mut Fixture, cx: &mut gpui::TestAppContext| {
        f.window
            .update(cx, |view, _, cx| view.read_cloud_messages(cx))
            .unwrap();
        f.one(methods::READ_MESSAGES)
    };
    let said = |f: &Fixture, cx: &mut gpui::TestAppContext| {
        f.window
            .update(cx, |view, _, _| {
                let said = view.cloud_read_refused();
                assert_eq!(view.has_composer_notices(), said.is_some());
                said
            })
            .unwrap()
    };
    let call = open(&mut f, cx);
    f.reply(
        cx,
        &call,
        json!({"refusal":{"reason":"conversation-unavailable","code":"cloud_task_session_not_registered"}}),
    );
    // The shared table's words and its code, never the server's own code,
    // and no reference: a read is about no message.
    let sentence = zuse_message_trace::code::lookup("conversation-unavailable")
        .unwrap()
        .text;
    assert_eq!(
        said(&f, cx),
        Some(format!("{sentence} (conversation-unavailable)"))
    );
    // No answer is not a refusal: what is shown stays, and it is read again.
    let call = open(&mut f, cx);
    let id = call["id"].as_u64().unwrap();
    f.window
        .update(cx, |view, _, cx| {
            view.receive(json!({"id":id,"err":"cloud_message_no_answer"}), cx)
        })
        .unwrap();
    assert!(said(&f, cx).is_some());
    f.tick(cx, 4);
    // The next read that succeeds clears it.
    f.read(cx, 1, vec![]);
    assert_eq!(said(&f, cx), None);
    // And no answer alone shows nothing.
    let call = open(&mut f, cx);
    let id = call["id"].as_u64().unwrap();
    f.window
        .update(cx, |view, _, cx| {
            view.receive(json!({"id":id,"err":"cloud_message_no_answer"}), cx)
        })
        .unwrap();
    assert_eq!(said(&f, cx), None);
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

struct Outer {
    window: gpui::WindowHandle<WorkspaceView>,
    outgoing: UnboundedReceiver<Value>,
    _events: UnboundedSender<Value>,
    /// The guest view's request ids of its submit, act and read.
    child_ids: [u64; 3],
    /// The same three calls as the outer view sent them on.
    passed: Vec<Value>,
    /// The guest view's own reads of its records, on opening.
    opening: Vec<Value>,
}
/// An outer cloud view whose computer is in `state`, and its guest view's
/// three message calls. Each must leave as it is, named with the computer
/// and the account, and never as an old call.
fn outer(cx: &mut gpui::TestAppContext, state: &str) -> Outer {
    cx.update(initialize);
    let (requests, mut outgoing) = futures::channel::mpsc::unbounded();
    let (events, incoming) = futures::channel::mpsc::unbounded();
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
            view.cloud.status = json!({"state":state});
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
    let mut passed: Vec<Value> = vec![];
    while let Ok(frame) = outgoing.try_recv() {
        // A live guest view's other calls leave wrapped; a message never does.
        let method = frame["method"].as_str().unwrap_or_default();
        let wrapped = frame["params"]["method"].as_str().unwrap_or_default();
        let old = if method == methods::CLOUD_RPC {
            is_message_call(wrapped) || OLD.contains(&wrapped)
        } else {
            OLD.contains(&method)
        };
        assert!(!old, "an old call left for a cloud conversation: {frame}");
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
    // The guest view reads its records by itself when it opens, whatever
    // its viewer may do: that read is passed on the same way.
    let (opening, passed): (Vec<Value>, Vec<Value>) = passed.into_iter().partition(|frame| {
        frame["method"] == methods::READ_MESSAGES && frame["params"].get("since").is_none()
    });
    assert!(opening.len() <= 1, "{opening:?}");
    assert_eq!(passed.len(), 3, "{passed:?}");
    assert_eq!(passed[0]["method"], methods::SUBMIT_MESSAGE);
    assert_eq!(passed[0]["params"], named(submit));
    assert_eq!(passed[1]["method"], methods::ACT_ON_MESSAGE);
    assert_eq!(passed[1]["params"], named(act));
    assert_eq!(passed[2]["method"], methods::READ_MESSAGES);
    assert_eq!(passed[2]["params"], named(read));
    Outer {
        window,
        outgoing,
        _events: events,
        child_ids,
        passed,
        opening,
    }
}

#[gpui::test]
fn the_outer_view_passes_the_three_calls_through_named_with_the_conversation(
    cx: &mut gpui::TestAppContext,
) {
    let Outer {
        window,
        mut outgoing,
        child_ids,
        passed,
        opening,
        ..
    } = outer(cx, "paused");
    assert_eq!(opening.len(), 1, "a saved-history view reads its records");
    // Each answer reaches the guest view under its own request id, and so
    // does an error (no answer).
    window
        .update(cx, |view, _, cx| {
            assert!(
                view.receive_cloud(&json!({"id":opening[0]["id"],"ok":records(3, vec![])}), cx)
            );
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

/// A view that opens on a computer already awake has no saved-history view
/// first: its guest view's calls take the other way out.
#[gpui::test]
fn a_view_that_opens_live_passes_the_three_calls_through_too(cx: &mut gpui::TestAppContext) {
    let Outer { window, passed, .. } = outer(cx, "ready");
    assert_eq!(passed.len(), 3);
    window
        .update(cx, |view, window, _| {
            view.close_cloud();
            window.remove_window();
        })
        .unwrap();
    cx.run_until_parked();
}
