use super::super::test_chat::{Chat, refused, taken};
use super::*;

const HOUR: Duration = Duration::from_secs(60 * 60);

fn unsent(chat: &Chat, cx: &mut gpui::TestAppContext) -> bool {
    chat.composer
        .read_with(cx, |c, cx| c.unsent_input_key(cx).is_some())
}
/// The messages handed to the engine from now on, in order, each saved.
fn handed(chat: &mut Chat, cx: &mut gpui::TestAppContext) -> Vec<String> {
    let mut texts = Vec::new();
    while let Some(request) = chat.next(cx) {
        if request["method"] == methods::OUTBOX_SEND {
            texts.push(
                request["params"]["submit"]["content"]["text"]
                    .as_str()
                    .unwrap()
                    .to_owned(),
            );
            chat.saved(&request, cx);
        }
    }
    texts
}
/// A message the server has, which ended badly.
fn failed(id: &str, attempt: u32) -> Value {
    json!({"messageId":id,"sessionId":"session","state":"failed","attempt":attempt,
        "revision":attempt,"acceptedAt":1,"noticeOpen":true,"canRetry":true,
        "input":{"text":"Run the tests"}})
}

#[gpui::test]
fn a_message_only_this_window_has_counts_as_unsent_input(cx: &mut gpui::TestAppContext) {
    let mut chat = Chat::new(cx);
    chat.send("Look at this", false, cx);
    let (request, _) = chat.handed_over(cx);
    assert!(unsent(&chat, cx));
    // The engine saved it: closing the app no longer loses it.
    chat.saved(&request, cx);
    assert!(!unsent(&chat, cx));
    assert_eq!(chat.echoed(cx).len(), 1, "still on its way");
}

/// I3: nobody answers for an hour. The message stays in the chat under its
/// id; it never returns to the draft and is never handed over again.
#[gpui::test]
fn an_unanswered_message_stays_in_the_chat_and_never_returns_to_the_draft(
    cx: &mut gpui::TestAppContext,
) {
    for queue in [false, true] {
        let mut chat = Chat::new(cx);
        chat.send("Look at this", queue, cx);
        let (request, message) = chat.handed_over(cx);
        chat.saved(&request, cx);
        for _ in 0..60 {
            chat.wait(HOUR / 60, cx);
        }
        assert_eq!(chat.draft(cx), "");
        assert_eq!(chat.failure(cx), None);
        // In the chat, or behind the running turn: once.
        let mut shown: Vec<_> = chat.echoed(cx).into_iter().map(|(_, text)| text).collect();
        shown.extend(chat.queued(cx));
        assert_eq!(shown, ["Look at this"]);
        assert!(
            handed(&mut chat, cx).is_empty(),
            "one message, one hand-over"
        );
        // The same after the chat was closed and opened again.
        chat.reopen(cx);
        chat.say(cx);
        assert_eq!(chat.draft(cx), "");
        let id = message.submit.message_id.clone();
        assert_eq!(chat.echoed(cx), [(id, "Look at this".to_owned())]);
    }
}

/// Refused: it leaves the chat and returns to the draft with the reason, and
/// only then does the engine let go of it.
#[gpui::test]
fn a_cloud_send_joins_the_chat_at_once_and_returns_to_the_draft_when_refused(
    cx: &mut gpui::TestAppContext,
) {
    let mut chat = Chat::new(cx);
    chat.send("Look at this", false, cx);
    assert_eq!(chat.draft(cx), "", "the draft clears at once");
    assert_eq!(chat.echoed(cx).len(), 1, "and it is in the chat at once");
    let (request, message) = chat.handed_over(cx);
    assert_eq!(message.submit.intent, Intent::Run);
    chat.refuse(&request, "cloud_workspace_deleted", cx);
    assert!(chat.echoed(cx).is_empty());
    assert_eq!(chat.draft(cx), "Look at this");
    let failure = chat.failure(cx).unwrap();
    assert!(failure.contains("cloud_workspace_deleted"), "{failure}");
    assert!(handed(&mut chat, cx).is_empty(), "nothing sends it later");
}

/// Retry runs the same message again under its id: nothing is handed over,
/// no new id is minted.
#[gpui::test]
fn retry_is_the_same_message(cx: &mut gpui::TestAppContext) {
    let mut chat = Chat::new(cx);
    chat.records = vec![failed("m1", 1)];
    chat.say(cx);
    chat.composer.update(cx, |c, cx| {
        assert_eq!(c.cloud_notices()[0].message_id, "m1");
        c.act_on_outcome("m1", Verb::Retry, cx);
    });
    let act = chat.asked(methods::ACT_ON_MESSAGE, cx);
    assert_eq!(act["params"]["messageId"], "m1");
    assert_eq!(act["params"]["sessionId"], "session");
    assert_eq!(act["params"]["act"], json!({"verb":"retry"}));
    let receipt = json!({"messageId":"m1","state":"accepted","attempt":2,"revision":7});
    chat.answer(&act, json!({ "receipt": receipt }), cx);
    chat.composer.update(cx, |c, _| {
        assert!(
            c.cloud_notices().is_empty(),
            "an older read can't bring it back"
        );
    });
    assert!(handed(&mut chat, cx).is_empty());
    // Its next failure is news.
    chat.records = vec![failed("m1", 2)];
    chat.say(cx);
    chat.composer
        .update(cx, |c, _| assert_eq!(c.cloud_notices()[0].attempt, 2));
}

/// A press that can't be carried out says so.
#[gpui::test]
fn a_press_that_cannot_act_says_why(cx: &mut gpui::TestAppContext) {
    let mut chat = Chat::new(cx);
    chat.composer
        .update(cx, |c, cx| c.act_on_outcome("gone", Verb::Retry, cx));
    let said = chat.failure(cx).expect("why");
    assert!(said.starts_with("Couldn't retry the message"), "{said}");
    // Pressed twice, it is asked for once; another one waits for it.
    let mut second = failed("m2", 1);
    second["acceptedAt"] = json!(2);
    chat.records = vec![failed("m1", 1), second];
    chat.say(cx);
    for id in ["m1", "m1"] {
        chat.composer
            .update(cx, |c, cx| c.act_on_outcome(id, Verb::Retry, cx));
        assert_eq!(chat.failure(cx), None);
    }
    chat.composer
        .update(cx, |c, cx| c.act_on_outcome("m2", Verb::Dismiss, cx));
    let said = chat.failure(cx).expect("why");
    assert!(said.starts_with("Couldn't dismiss the message"), "{said}");
    let acts = std::iter::from_fn(|| chat.next(cx));
    let acts = acts.filter(|request| request["method"] == methods::ACT_ON_MESSAGE);
    assert_eq!(acts.count(), 1);
}

/// A message its computer lost keeps its row with Retry when a newer message
/// came after it: Retry there runs that message, not the newest.
#[gpui::test]
fn an_interrupted_message_keeps_its_retry_behind_a_newer_message(cx: &mut gpui::TestAppContext) {
    let mut chat = Chat::new(cx);
    let lost = json!({"messageId":"m1","sessionId":"session","state":"interrupted","attempt":1,
        "revision":1,"acceptedAt":1,"noticeOpen":true,"canRetry":true,
        "outcomeCode":"runtime_lost","input":{"text":"Run the tests"}});
    let done = json!({"messageId":"m2","sessionId":"session","state":"finished","attempt":1,
        "revision":2,"acceptedAt":2,"input":{"text":"And then this"}});
    chat.records = vec![lost, done];
    chat.say(cx);
    chat.composer.update(cx, |c, cx| {
        let open: Vec<&str> = c
            .cloud_notices()
            .iter()
            .map(|record| record.message_id.as_str())
            .collect();
        assert_eq!(open, ["m1"]);
        c.act_on_outcome("m1", Verb::Retry, cx);
    });
    let act = chat.asked(methods::ACT_ON_MESSAGE, cx);
    assert_eq!(act["params"]["messageId"], "m1");
    assert_eq!(act["params"]["act"], json!({"verb":"retry"}));
}

/// A failure is over the composer only while its message is the newest: the
/// next one moves it under its own message, and it stays there when that one
/// finishes.
#[gpui::test]
fn a_failure_goes_under_its_message_once_a_newer_one_was_sent(cx: &mut gpui::TestAppContext) {
    let mut chat = Chat::new(cx);
    let bar = |chat: &Chat, cx: &mut gpui::TestAppContext| {
        chat.composer.update(cx, |c, _| {
            c.cloud_notice().map(|record| record.message_id.clone())
        })
    };
    let under = |chat: &Chat, cx: &mut gpui::TestAppContext| -> Vec<(String, bool)> {
        chat.state.read_with(cx, |state, _| {
            let notes = state.message_notes.iter();
            notes
                .filter_map(|(id, note)| Some((id.clone(), note.failed.as_ref()?.can_retry)))
                .collect()
        })
    };
    let mut ran = failed("m1", 1);
    ran["startedAt"] = json!(1);
    let later = |id: &str, state: &str, at: i64| {
        json!({"messageId":id,"sessionId":"session","state":state,"attempt":1,"revision":at,
            "acceptedAt":at,"input":{"text":id}})
    };
    chat.records = vec![ran.clone()];
    chat.say(cx);
    assert_eq!(bar(&chat, cx).as_deref(), Some("m1"));
    assert_eq!(under(&chat, cx), []);
    // One that waits in the queue has not come after it yet.
    let mut waiting = later("queued", "held", 2);
    waiting["intent"] = json!("queue");
    waiting["position"] = json!(1);
    chat.records = vec![ran.clone(), waiting];
    chat.say(cx);
    assert_eq!(bar(&chat, cx).as_deref(), Some("m1"));
    let below = [("m1".to_owned(), true)];
    for state in ["started", "finished"] {
        chat.records = vec![ran.clone(), later("m2", state, 2)];
        chat.say(cx);
        assert_eq!(bar(&chat, cx), None, "{state}");
        assert_eq!(under(&chat, cx), below, "{state}");
    }
    chat.records.push(later("m3", "finished", 3));
    chat.say(cx);
    assert_eq!(bar(&chat, cx), None);
    assert_eq!(under(&chat, cx), below);
    // Retried there, the note is gone at once.
    chat.composer
        .update(cx, |c, cx| c.act_on_outcome("m1", Verb::Retry, cx));
    let act = chat.asked(methods::ACT_ON_MESSAGE, cx);
    assert_eq!(act["params"]["messageId"], "m1");
    let receipt = json!({"messageId":"m1","state":"accepted","attempt":2,"revision":7});
    chat.answer(&act, json!({ "receipt": receipt }), cx);
    assert_eq!(under(&chat, cx), []);
}

/// A message that ended without running is in no transcript. It stands where
/// it was sent, as this person's message, with what went wrong under it, also
/// once dismissed. When a transcript has it, it shows once.
#[gpui::test]
fn a_message_that_never_ran_keeps_its_place(cx: &mut gpui::TestAppContext) {
    let (_dir, _) = crate::composer::tests::composer_focus_window(cx);
    let mut chat = Chat::new(cx);
    let row = |chat: &Chat, cx: &mut gpui::TestAppContext, id: &str, at: i64| {
        chat.state.read_with(cx, |state, _| {
            let mut entry = state.user_echo(id, format!("text:{id}"), id.into(), at);
            entry.status = Some(zuse_doc::MessageStatus::Complete);
            entry
        })
    };
    let mut rows = vec![row(&chat, cx, "first", 1), row(&chat, cx, "last", 9)];
    chat.state
        .update(cx, |state, _| state.apply_transcript(rows.clone()));
    let mut lost = failed("m1", 1);
    lost["acceptedAt"] = json!(3);
    lost["input"]["computerFiles"] = json!(["/data/up/plan.pdf", "/data/up/shot.png"]);
    let mut second = failed("m2", 1);
    second["acceptedAt"] = json!(4);
    second["state"] = json!("interrupted");
    let mut done = failed("last", 1);
    done["state"] = json!("finished");
    done["acceptedAt"] = json!(9);
    done["noticeOpen"] = json!(false);
    chat.records = vec![lost, second, done];
    chat.say(cx);
    let state = chat.state.clone();
    let window = cx.add_window(|_, cx| crate::transcript::Transcript::new(state, cx));
    let view = window.root(cx).unwrap();
    let shown = |cx: &mut gpui::TestAppContext| -> Vec<String> {
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            let mut ids: Vec<String> = Vec::new();
            for row in view.rows().iter() {
                if ids.last().is_none_or(|last| *last != *row.entry_id) {
                    ids.push(row.entry_id.to_string());
                }
            }
            ids
        })
    };
    let under = |chat: &Chat, cx: &mut gpui::TestAppContext, id: &str| {
        chat.state.read_with(cx, |state, _| {
            let note = state.message_notes.get(id)?.failed.clone()?;
            Some((note.said, note.can_retry))
        })
    };
    assert_eq!(shown(cx), ["first", "m1", "m2", "last"]);
    for id in ["m1", "m2"] {
        let (said, retry) = under(&chat, cx, id).expect("why it did not run");
        assert!(said.starts_with("Message didn't go through"), "{said}");
        assert!(said.contains("Reference: "), "{said}");
        assert!(retry);
    }
    view.read_with(cx, |view, _| {
        let rows = view.rows();
        let row = rows.iter().find(|row| &*row.entry_id == "m1").unwrap();
        let crate::transcript::RowKind::User {
            text, attachments, ..
        } = &row.kind
        else {
            panic!("this person's message")
        };
        assert!(text.contains("Run the tests"), "{text}");
        let names: Vec<_> = attachments.iter().map(|file| file.name.as_str()).collect();
        assert_eq!(names, ["plan.pdf", "shot.png"]);
    });

    // Dismissed: only its buttons go, also when the server says so and after
    // the chat was opened again.
    chat.composer
        .update(cx, |c, cx| c.act_on_outcome("m1", Verb::Dismiss, cx));
    let act = chat.asked(methods::ACT_ON_MESSAGE, cx);
    let receipt = json!({"messageId":"m1","state":"failed","attempt":1,"revision":7});
    chat.answer(&act, json!({ "receipt": receipt }), cx);
    for reopened in [false, true] {
        if reopened {
            chat.reopen(cx);
        }
        chat.records[0]["noticeOpen"] = json!(false);
        chat.say(cx);
        assert_eq!(shown(cx), ["first", "m1", "m2", "last"]);
        let (said, retry) = under(&chat, cx, "m1").expect("the reason stays");
        assert!(said.contains("Reference: ") && !retry);
    }

    // The computer wrote the second one down after all.
    rows.insert(1, row(&chat, cx, "m2", 4));
    chat.state.update(cx, |state, cx| {
        state.apply_transcript(rows.clone());
        cx.notify();
    });
    assert_eq!(shown(cx), ["first", "m1", "m2", "last"]);

    // Run again: it is on its way like any other, until the transcript has it.
    chat.records[0]["state"] = json!("accepted");
    chat.records[0]["attempt"] = json!(2);
    chat.say(cx);
    assert_eq!(shown(cx), ["first", "m2", "last", "m1"]);
    assert_eq!(under(&chat, cx, "m1"), None);
}

/// A worker thread's report, an Intern's message to its own thread and a turn
/// a computer started itself were written by nobody: when one fails, nobody is
/// asked about it. Every other origin, an unknown one and none is shown.
#[gpui::test]
fn a_message_nobody_wrote_never_asks_about_its_failure(cx: &mut gpui::TestAppContext) {
    use zuse_protocol::messages::origin;
    let header =
        "[Message from Intern {\"internId\":\"i\",\"chatId\":\"c\",\"name\":\"Audit\"}]\n\n";
    let internal = [origin::REPORT, origin::OWN_THREAD, origin::SELF_STARTED];
    let others = [None, Some("a-later-origin")];
    let known = origin::ALL.into_iter().map(Some);
    for origin in known.chain(others) {
        for ran in [false, true] {
            let mut chat = Chat::new(cx);
            let mut mine = failed("mine", 1);
            mine["startedAt"] = json!(1);
            let mut other = failed("other", 1);
            other["acceptedAt"] = json!(2);
            other["input"]["text"] = json!(format!("{header}Status: done"));
            if let Some(origin) = origin {
                other["origin"] = json!(origin);
            }
            if ran {
                other["startedAt"] = json!(2);
            }
            chat.records = vec![mine, other];
            chat.say(cx);
            let hidden = origin.is_some_and(|it| internal.contains(&it));
            let over = chat.composer.update(cx, |c, _| {
                c.cloud_notice().map(|record| record.message_id.clone())
            });
            let noted = chat.state.read_with(cx, |state, _| {
                let unrun = state.unrun(false).into_iter().any(|it| it.id == "other");
                assert_eq!(unrun, !hidden && !ran, "{origin:?} ran={ran}");
                state.message_notes.contains_key("other")
            });
            if hidden {
                // Nor does it take the place of this person's newest message.
                assert_eq!(over.as_deref(), Some("mine"), "{origin:?} ran={ran}");
                assert!(!noted, "{origin:?} ran={ran}");
            } else {
                assert!(noted || over.as_deref() == Some("other"), "{origin:?}");
            }
        }
    }
}

/// One sent before the first loaded row comes with the earlier history.
#[gpui::test]
fn an_older_message_that_never_ran_waits_for_its_page(cx: &mut gpui::TestAppContext) {
    let mut chat = Chat::new(cx);
    chat.state.update(cx, |state, _| {
        let entry = state.user_echo("m2", "text:m2".into(), "Later".into(), 5);
        state.apply_transcript(vec![entry]);
    });
    chat.records = vec![failed("m1", 1)];
    chat.say(cx);
    chat.state.read_with(cx, |state, _| {
        assert!(state.unrun(true).is_empty());
        assert_eq!(state.unrun(false)[0].id, "m1");
    });
}

/// A picture sent to a sleeping computer is in the message at once, and it
/// stays when the saved history names the file by where the computer keeps
/// it: that computer is not connected, the picture is here.
#[gpui::test]
fn a_picture_sent_to_a_sleeping_computer_is_in_its_message(cx: &mut gpui::TestAppContext) {
    use crate::attachments::{AttachmentSnapshot, SENT_HERE, stage_png_bytes};
    let picture = |name: &str, side: u32| {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(side, side)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        stage_png_bytes(name.to_owned(), bytes.into_inner())
    };
    let shown = |path: &str| match crate::attachments::attachment_snapshot(SENT_HERE, path) {
        AttachmentSnapshot::Loaded(image) => Some(image.image.id),
        _ => None,
    };
    let mut chat = Chat::new(cx);
    // Two pasted pictures often have one name.
    let staged = [picture("My shot.png", 3), picture("My shot.png", 4)];
    let ids = staged.clone().map(|file| file.image().unwrap().id);
    chat.composer.update(cx, |c, cx| {
        let key = c.current_key.clone();
        c.drafts.stage(&key, staged.to_vec(), None);
        cx.notify();
    });
    chat.send("Look at this", false, cx);
    let echoed = chat.echoed(cx);
    let [(id, text)] = &echoed[..] else {
        panic!("one message: {echoed:?}")
    };
    let sent = crate::attachments::parse_user_message_images(text);
    assert!(sent.text.contains("Look at this"));
    let paths: Vec<_> = sent
        .attachments
        .iter()
        .map(|att| att.path.clone())
        .collect();
    assert_eq!(paths.len(), 2);
    assert_eq!([shown(&paths[0]), shown(&paths[1])], ids.map(Some));
    // What the computer calls them.
    let there = [
        "/data/cloud-assets/a1/My_shot.png",
        "/data/cloud-assets/b2/My_shot.jpg",
    ];
    assert_eq!(shown(there[0]), None);
    crate::attachments::show_sent("another-message", &there);
    assert_eq!(shown(there[0]), None);
    crate::attachments::show_sent(id, &there);
    assert_eq!([shown(there[0]), shown(there[1])], ids.map(Some));
}

/// "Didn't go through" is only for a message that never ran. A turn that
/// started and then failed says the turn failed, with its code.
#[gpui::test]
fn a_turn_that_started_and_then_failed_is_not_called_unsent(cx: &mut gpui::TestAppContext) {
    let mut chat = Chat::new(cx);
    let mut ran = failed("m1", 1);
    ran["startedAt"] = json!(5);
    ran["outcomeCode"] = json!("managed_inference_provider_stream_error");
    let mut never = failed("m2", 1);
    never["acceptedAt"] = json!(2);
    // One its computer lost part way ran too.
    let mut lost = ran.clone();
    lost["messageId"] = json!("m0");
    lost["state"] = json!("interrupted");
    lost["acceptedAt"] = json!(0);
    chat.records = vec![lost, ran, never];
    chat.say(cx);
    chat.composer.update(cx, |c, _| {
        let said: Vec<&str> = c
            .cloud_notices()
            .into_iter()
            .map(|record| super::notice_wording(record).title)
            .collect();
        assert_eq!(
            said,
            [
                "The turn failed",
                "The turn failed",
                "Message didn't go through"
            ]
        );
    });
}

/// A person's Stop caught a message before the agent read it: the row under it
/// says stopped, never failed, with Retry and Dismiss.
#[gpui::test]
fn a_message_stopped_before_the_agent_read_it_says_so(cx: &mut gpui::TestAppContext) {
    let mut chat = Chat::new(cx);
    let mut stopped = failed("m1", 1);
    stopped["state"] = json!("interrupted");
    stopped["outcomeCode"] = json!("stopped");
    chat.records = vec![stopped];
    chat.say(cx);
    chat.composer.update(cx, |c, cx| {
        let record = c.cloud_notices()[0];
        let wording = super::notice_wording(record);
        assert_eq!(wording.title, "Message stopped");
        assert_eq!(
            wording.next,
            "It was stopped before the agent read it. Retry to send it again."
        );
        let note = c.state.read(cx).message_notes["m1"].failed.clone().unwrap();
        assert!(note.said.starts_with("Message stopped."), "{}", note.said);
        assert!(note.can_retry && note.open);
    });
}

/// Two messages that ended badly each have their own row.
#[gpui::test]
fn every_message_that_ended_badly_has_its_own_row(cx: &mut gpui::TestAppContext) {
    let mut chat = Chat::new(cx);
    let mut second = failed("m2", 1);
    second["acceptedAt"] = json!(2);
    chat.records = vec![second, failed("m1", 1)];
    chat.say(cx);
    chat.composer.update(cx, |c, _| {
        let open: Vec<&str> = c
            .cloud_notices()
            .iter()
            .map(|record| record.message_id.as_str())
            .collect();
        assert_eq!(open, ["m1", "m2"], "oldest first");
    });
}

/// A message sent before the chat was last closed is in it again, and one
/// refused meanwhile returns to the draft of whoever opens the chat.
#[gpui::test]
fn a_message_is_there_when_its_chat_opens_again(cx: &mut gpui::TestAppContext) {
    let send = json!({"conversation":{"accountId":"owner","workspaceId":"task",
        "sessionId":"session"},"submit":{"messageId":"old","content":{"text":"Before the restart"},
        "intent":"run"}});
    let mut chat = Chat::new(cx);
    assert_eq!(
        chat.earlier["params"]["conversation"]["workspaceId"],
        "task"
    );
    chat.rows = vec![taken(&send)];
    chat.say(cx);
    let shown = [("old".to_owned(), "Before the restart".to_owned())];
    assert_eq!(chat.echoed(cx), shown);
    // Refused while nobody showed the chat.
    let mut chat = Chat::new(cx);
    chat.rows = vec![refused(&send, "cloud_plan_required")];
    chat.say(cx);
    assert_eq!(chat.draft(cx), "Before the restart");
    assert!(chat.failure(cx).unwrap().contains("cloud_plan_required"));
    assert!(chat.echoed(cx).is_empty());
    let ack = chat.asked(methods::OUTBOX_ACK, cx);
    assert_eq!(ack["params"]["messageId"], "old");
    chat.answer(&ack, json!({}), cx);
    // The engine says so once more before it lets go: nothing doubles.
    chat.say(cx);
    chat.rows.clear();
    chat.say(cx);
    assert_eq!(chat.draft(cx), "Before the restart");
    // The chat is read once.
    chat.composer.update(cx, |c, cx| c.watch_outbox(cx));
    assert!(
        std::iter::from_fn(|| chat.next(cx)).all(|asked| asked["method"] != methods::OUTBOX_WATCH)
    );
}

/// A message that comes back brings its files: the engine kept them.
#[gpui::test]
fn a_message_that_comes_back_keeps_its_files(cx: &mut gpui::TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let (table, shot) = (
        folder.path().join("0-sales.csv"),
        folder.path().join("1-shot.png"),
    );
    std::fs::write(&table, b"a,b\n1,2\n").unwrap();
    std::fs::write(&shot, b"not really a picture").unwrap();
    let send = json!({"conversation":{"accountId":"owner","workspaceId":"task",
        "sessionId":"session"},"submit":{"messageId":"with-files","content":{"text":"Plot this"},
        "intent":"run"},"files":[
            {"name":"sales.csv","mimeType":"text/csv","path":table},
            {"name":"shot.png","mimeType":"image/png","path":shot},
            {"name":"gone.txt","mimeType":"text/plain","path":folder.path().join("2-gone.txt")}]});
    let mut chat = Chat::new(cx);
    chat.rows = vec![refused(&send, "cloud_plan_required")];
    chat.say(cx);
    assert_eq!(chat.draft(cx), "Plot this");
    chat.composer.read_with(cx, |c, _| {
        let files: Vec<_> = c
            .staged()
            .iter()
            .map(|file| {
                (
                    file.name.as_str(),
                    file.bytes().to_vec(),
                    file.source.is_some(),
                )
            })
            .collect();
        assert_eq!(
            files,
            [
                ("sales.csv", b"a,b\n1,2\n".to_vec(), false),
                ("shot.png", b"not really a picture".to_vec(), false),
            ]
        );
    });
    let failure = chat.failure(cx).unwrap();
    assert!(
        failure.contains("gone.txt") && failure.contains("again"),
        "{failure}"
    );
    chat.asked(methods::OUTBOX_ACK, cx);
}

/// The files of a message go to the engine as files on this device, with
/// the message: the app uploads nothing.
#[gpui::test]
fn a_message_takes_its_files_to_the_engine(cx: &mut gpui::TestAppContext) {
    let mut chat = Chat::new(cx);
    chat.composer.update(cx, |c, cx| {
        let file = StagedAttachment::from_file("notes.txt", b"hello".to_vec());
        c.adopt_staged_attachments(c.current_key.clone(), vec![file], cx)
    });
    chat.send("Read this", false, cx);
    let (request, message) = chat.handed_over(cx);
    assert!(message.submit.content.attachments.is_empty());
    let [file] = &message.files[..] else {
        panic!("one file: {:?}", message.files);
    };
    assert_eq!(file.name, "notes.txt");
    assert_eq!(std::fs::read(&file.path).unwrap(), b"hello");
    chat.saved(&request, cx);
    assert!(
        !std::path::Path::new(&file.path).exists(),
        "the engine has its own copy"
    );
    assert!(chat.composer.read_with(cx, |c, _| c.staged().is_empty()));
}

/// A message with files sent while a turn runs still asks to join it, in
/// its one call: the server says what becomes of it, never this app.
#[gpui::test]
fn a_message_with_files_sent_while_a_turn_runs_asks_to_join_it(cx: &mut gpui::TestAppContext) {
    let mut chat = Chat::new(cx);
    chat.composer.update(cx, |c, cx| {
        let file = StagedAttachment::from_file("notes.txt", b"hello".to_vec());
        c.adopt_staged_attachments(c.current_key.clone(), vec![file], cx)
    });
    chat.send("Read this", true, cx);
    let (method, params) = one_call(&mut chat, cx);
    assert_eq!(method, methods::OUTBOX_SEND);
    assert_eq!(params["submit"]["intent"], "join-turn");
    assert_eq!(params["files"][0]["name"], "notes.txt");
}

/// A cloud computer makes no suggestions from this device's setting, so a
/// message for one carries exactly what its turn runs with: the hidden
/// suggestion option made every such message differ from the running turn.
#[gpui::test]
fn a_message_for_a_cloud_computer_carries_no_suggestion_setting(cx: &mut gpui::TestAppContext) {
    let chat = Chat::local(cx);
    let option = zuse_protocol::PROMPT_SUGGESTIONS_OPTION;
    chat.composer.read_with(cx, |c, cx| {
        assert!(crate::settings::current(cx).prompt_suggestions_enabled);
        let resolved = c.pickers.read(cx).resolved(cx);
        let engine = c.state.read(cx).engine().cloned().unwrap();
        let cloud = Route::Cloud(crate::state::CloudTarget {
            controller: engine.clone().into(),
            subject: "owner".into(),
            organization: None,
            workspace: "computer".into(),
            initial_session: "session".into(),
        });
        let sent = cloud.settings(resolved.clone(), cx);
        assert!(!sent.model_options.contains_key(option));
        assert_eq!(sent.model_options, resolved.model_options);
        // This computer's own engine makes them.
        let here = Route::Engine(engine).settings(resolved, cx);
        assert_eq!(here.model_options[option], true);
    });
}

/// Three sent quickly are handed over one after another, in order (I5).
#[gpui::test]
fn messages_are_handed_over_in_the_order_they_were_sent(cx: &mut gpui::TestAppContext) {
    let mut chat = Chat::new(cx);
    for text in ["One", "Two", "Three"] {
        chat.send(text, false, cx);
    }
    let (first, message) = chat.handed_over(cx);
    assert_eq!(message.submit.content.text, "One");
    assert!(chat.next(cx).is_none(), "the second waits for the first");
    chat.saved(&first, cx);
    assert_eq!(handed(&mut chat, cx), ["Two", "Three"]);
    assert_eq!(chat.echoed(cx).len(), 3);
}

/// What the text of a hand-over is.
fn text_of(request: &Value) -> &str {
    let text = &request["params"]["submit"]["content"]["text"];
    text.as_str().unwrap()
}
/// The messages of a chat on a connected computer (an Intern's), sent
/// quickly, the first with a file. Returns the file's first upload.
fn three_with_a_file_first(chat: &mut Chat, cx: &mut gpui::TestAppContext) -> Value {
    chat.composer.update(cx, |c, cx| {
        let file = StagedAttachment::from_file("notes.txt", b"hello".to_vec());
        c.adopt_staged_attachments(c.current_key.clone(), vec![file], cx)
    });
    for text in ["One", "Two", "Three"] {
        chat.send(text, false, cx);
    }
    let asked: Vec<Value> = std::iter::from_fn(|| chat.next(cx)).collect();
    let passed = asked
        .iter()
        .filter(|it| it["method"] == methods::OUTBOX_SEND);
    let passed: Vec<_> = passed.map(text_of).collect();
    assert!(passed.is_empty(), "{passed:?} passed the one uploading");
    let mut uploads = asked
        .iter()
        .filter(|it| it["method"] == methods::UPLOAD_CHUNK);
    uploads.next().expect("its file goes up").clone()
}

/// A message takes its place when it is sent: one whose file is still going
/// up is not passed, and each goes once the one before it was taken.
#[gpui::test]
fn a_message_uploading_its_file_keeps_its_place(cx: &mut gpui::TestAppContext) {
    let mut chat = Chat::connected(cx);
    let upload = three_with_a_file_first(&mut chat, cx);
    chat.answer(&upload, json!({}), cx);
    let commit = chat.asked(methods::UPLOAD_COMMIT, cx);
    chat.answer(&commit, json!({"path":"/uploads/notes.txt"}), cx);
    for text in ["One", "Two", "Three"] {
        let (request, _) = chat.handed_over(cx);
        assert_eq!(text_of(&request), text);
        // The answer is late: nothing goes meanwhile.
        chat.wait(Duration::from_secs(5), cx);
        while let Some(other) = chat.next(cx) {
            assert_ne!(other["method"], methods::OUTBOX_SEND);
        }
        chat.saved(&request, cx);
    }
}

/// A message whose file can't be uploaded leaves the line: it is back in the
/// draft with why, to be sent again, and those behind it go.
#[gpui::test]
fn a_message_whose_upload_fails_leaves_the_line(cx: &mut gpui::TestAppContext) {
    let mut chat = Chat::connected(cx);
    let upload = three_with_a_file_first(&mut chat, cx);
    chat.error(&upload, "disk full", cx);
    let mut sent = Vec::new();
    let mut quiet = 0;
    while quiet < 60 {
        let Some(request) = chat.next(cx) else {
            quiet += 1;
            chat.wait(Duration::from_secs(1), cx);
            continue;
        };
        quiet = 0;
        if request["method"] == methods::OUTBOX_SEND {
            sent.push(text_of(&request).to_owned());
            chat.saved(&request, cx);
        } else if request["method"] != methods::OUTBOX_WATCH {
            chat.error(&request, "disk full", cx);
        }
    }
    assert_eq!(sent, ["Two", "Three"]);
    assert_eq!(chat.draft(cx), "One");
    let staged = chat.composer.read_with(cx, |c, _| c.staged().len());
    assert_eq!(staged, 1, "with its file");
    assert!(chat.failure(cx).is_some(), "and why");
}

/// Another chat's messages don't wait for this one's, and a chat left while
/// its messages stand in line still sends them, in order, before a new one.
#[gpui::test]
fn a_chat_left_or_closed_keeps_its_line(cx: &mut gpui::TestAppContext) {
    let mut chat = Chat::new(cx);
    for text in ["One", "Two"] {
        chat.send(text, false, cx);
    }
    let (one, _) = chat.handed_over(cx);
    chat.composer.update(cx, |c, cx| {
        let elsewhere = crate::state::CloudTarget {
            controller: chat.controller.clone(),
            subject: "owner".into(),
            organization: None,
            workspace: "elsewhere".into(),
            initial_session: "other".into(),
        };
        let config = json!({"agent":"codex","model":"gpt-6.1-sol","runtimeMode":"full-access"});
        c.set_cloud_task(elsewhere, config, cx);
    });
    chat.send("Other", false, cx);
    let (other, _) = chat.handed_over(cx);
    assert_eq!(text_of(&other), "Other", "chats don't wait for each other");
    let target = one["params"]["conversation"].clone();
    chat.composer.update(cx, |c, cx| {
        let back = crate::state::CloudTarget {
            controller: chat.controller.clone(),
            subject: "owner".into(),
            organization: None,
            workspace: target["workspaceId"].as_str().unwrap().into(),
            initial_session: "session".into(),
        };
        let config = json!({"agent":"codex","model":"gpt-6.1-sol","runtimeMode":"full-access"});
        c.set_cloud_task(back, config, cx);
    });
    // Closed and opened again: a new composer, the same line.
    chat.reopen(cx);
    chat.send("Three", false, cx);
    assert!(
        std::iter::from_fn(|| chat.next(cx))
            .all(|request| request["method"] != methods::OUTBOX_SEND),
        "the first has no answer yet"
    );
    chat.saved(&one, cx);
    assert_eq!(handed(&mut chat, cx), ["Two", "Three"]);
}

/// The chat is closed while its message is handed over (a workspace switch):
/// the message is still saved, and it is in the chat when it opens again,
/// not in its draft.
#[gpui::test]
fn a_chat_closed_mid_send_still_sends_its_message(cx: &mut gpui::TestAppContext) {
    let mut chat = Chat::new(cx);
    chat.send("Look at this", false, cx);
    let (request, _) = chat.handed_over(cx);
    chat.reopen(cx);
    chat.saved(&request, cx);
    assert_eq!(chat.draft(cx), "");
    assert_eq!(chat.echoed(cx).len(), 1);
    assert!(handed(&mut chat, cx).is_empty());
}

/// Two windows show one chat: a refused message returns to one draft, once.
#[gpui::test]
fn two_composers_on_one_chat_return_a_message_once(cx: &mut gpui::TestAppContext) {
    let send = json!({"conversation":{"accountId":"owner","workspaceId":"task",
        "sessionId":"session"},"submit":{"messageId":"both","content":{"text":"Seen twice"},
        "intent":"run"}});
    let mut chat = Chat::new(cx);
    let first = chat.composer.clone();
    let target = first.read_with(cx, |c, _| c.native_cloud_target().cloned().unwrap());
    let second = cx.new(|cx| Composer::new(chat.state.clone(), cx));
    second.update(cx, |c, cx| {
        let config = json!({"agent":"codex","model":"gpt-6.1-sol","runtimeMode":"full-access"});
        c.set_cloud_task(target, config, cx);
    });
    let other = chat.asked(methods::OUTBOX_WATCH, cx);
    chat.rows = vec![refused(&send, "cloud_plan_required")];
    chat.say(cx);
    chat.stream(&other, json!({"sending": chat.rows, "records": []}), cx);
    let drafts =
        [&first, &second].map(|c| c.read_with(cx, |c, cx| c.input.read(cx).text().to_owned()));
    assert_eq!(drafts, ["Seen twice".to_owned(), String::new()]);
    let ack = chat.asked(methods::OUTBOX_ACK, cx);
    chat.answer(&ack, json!({}), cx);
    assert!(chat.next(cx).is_none(), "acknowledged once");
}

#[gpui::test]
fn plain_cloud_followup_steers_without_catalog_or_picker_override(cx: &mut gpui::TestAppContext) {
    let config = json!({"agent":"codex","model":"old-model","reasoning":"high"});
    let mut chat = Chat::with(config, cx);
    // The conversation's record: someone sent with another model.
    chat.settings = json!({"sessionId":"session","revision":3,"settings":{"harness":"codex",
        "model":"gpt-6.1-sol","reasoning":"high","sandbox":"workspace-write"}});
    chat.say(cx);
    chat.composer.update(cx, |c, cx| {
        let choice = c.pickers.read(cx).cloud_task_choice().unwrap();
        assert_eq!(choice.model.as_deref(), Some("gpt-6.1-sol"));
        assert_eq!(
            c.send_cloud_task_as("keep going".into(), true, true, cx),
            Some(true)
        );
    });
    assert_eq!(chat.handed_over(cx).1.submit.intent, Intent::JoinTurn);
}

/// A pick is this person's until a message carries it: no call saves it,
/// the message that is sent next has it, and a queued message keeps its own.
#[gpui::test]
fn a_pick_goes_with_the_next_message_and_nowhere_else(cx: &mut gpui::TestAppContext) {
    let mut chat = Chat::with(
        json!({"agent":"grok","model":"selected-grok","reasoning":"high",
            "modelOptions":{"speed":"fast"},"sandbox":"workspace-write"}),
        cx,
    );
    chat.composer.update(cx, |c, cx| {
        c.pickers.update(cx, |p, cx| {
            p.change_cloud_task_model_for_test("picked-grok", cx);
            p.set_cloud_task_sandbox(SandboxLevel::Auto, cx);
        });
    });
    assert!(chat.next(cx).is_none(), "a pick asks nobody");
    chat.queue("Keep this queued draft", cx);
    assert_eq!(
        chat.draft(cx),
        "",
        "a queued message leaves the draft at once"
    );
    let (_, message) = chat.handed_over(cx);
    assert_eq!(message.submit.intent, Intent::Queue);
    assert_eq!(message.submit.content.text, "Keep this queued draft");
    let settings = message.submit.settings.unwrap();
    assert_eq!(settings.harness, HarnessId::Grok);
    assert_eq!(settings.model, "picked-grok");
    assert_eq!(settings.model_options["speed"], "fast");
    assert_eq!(settings.sandbox, SandboxLevel::Auto);
}

/// One view, one state: a chat on this computer and one on a cloud computer
/// look the same at every step, sent or not.
#[gpui::test]
fn a_message_looks_the_same_in_a_local_and_a_cloud_chat(cx: &mut gpui::TestAppContext) {
    type Step = (String, Vec<String>, bool);
    fn screen(chat: &Chat, cx: &mut gpui::TestAppContext) -> Step {
        let shown = chat.echoed(cx).into_iter().map(|(_, text)| text).collect();
        let failure = chat.failure(cx).is_some_and(|why| why.contains("No room."));
        (chat.draft(cx), shown, failure)
    }
    let mut seen: Vec<[Step; 4]> = Vec::new();
    for cloud in [false, true] {
        let method = if cloud {
            methods::OUTBOX_SEND
        } else {
            methods::QUEUE_COMMAND
        };
        let open = |cx: &mut gpui::TestAppContext| {
            if cloud {
                Chat::new(cx)
            } else {
                Chat::local(cx)
            }
        };
        let mut chat = open(cx);
        chat.send("Look at this", false, cx);
        let sent = screen(&chat, cx);
        let request = chat.asked(method, cx);
        if cloud {
            chat.take(&request, cx);
        } else {
            chat.answer(&request, json!({"commandId":"c"}), cx);
        }
        let taken = screen(&chat, cx);
        let mut chat = open(cx);
        chat.send("Look at this", false, cx);
        let on_the_way = screen(&chat, cx);
        let request = chat.asked(method, cx);
        chat.error(&request, "No room.", cx);
        seen.push([sent, taken, on_the_way, screen(&chat, cx)]);
    }
    assert_eq!(seen[0], seen[1]);
    let [sent, taken, _, refused] = &seen[1];
    let shown = vec!["Look at this".to_owned()];
    assert_eq!(*sent, (String::new(), shown.clone(), false));
    assert_eq!(*taken, (String::new(), shown, false));
    assert_eq!(*refused, ("Look at this".to_owned(), vec![], true));
}

/// A message sent while a turn runs joins it, whatever was picked since:
/// no queue row, no notice. The pick goes with it, for the next turn.
#[gpui::test]
fn a_cloud_message_with_another_model_joins_the_running_turn(cx: &mut gpui::TestAppContext) {
    let mut chat = Chat::new(cx);
    chat.composer.update(cx, |c, cx| {
        c.pickers.update(cx, |p, cx| {
            p.change_cloud_task_model_for_test("another-model", cx);
        });
    });
    chat.send("Follow up", true, cx);
    let (request, message) = chat.handed_over(cx);
    assert_eq!(message.submit.intent, Intent::JoinTurn);
    assert_eq!(message.submit.settings.unwrap().model, "another-model");
    chat.take(&request, cx);
    assert!(chat.queued(cx).is_empty(), "a steer is no queue row");
    assert_eq!(chat.failure(cx), None);
}

/// The calls asked of the engine from now on that send, queue or act on a
/// message, each answered.
fn message_calls(chat: &mut Chat, cx: &mut gpui::TestAppContext) -> Vec<(String, Value)> {
    let about_messages = [
        methods::OUTBOX_SEND,
        methods::ACT_ON_MESSAGE,
        methods::QUEUE_COMMAND,
        methods::QUEUE_MESSAGE,
        methods::STEER_QUEUED_MESSAGE_NOW,
        methods::SEND_QUEUED_MESSAGE_NOW,
    ];
    let mut calls = Vec::new();
    while let Some(request) = chat.next(cx) {
        let method = request["method"].as_str().unwrap_or_default().to_owned();
        if !about_messages.contains(&method.as_str()) {
            continue;
        }
        match method.as_str() {
            methods::OUTBOX_SEND => chat.take(&request, cx),
            methods::QUEUE_MESSAGE => chat.answer(&request, json!({"id":"q1"}), cx),
            _ => chat.answer(&request, json!({"commandId":"c"}), cx),
        }
        calls.push((method, request["params"].clone()));
    }
    calls
}
fn one_call(chat: &mut Chat, cx: &mut gpui::TestAppContext) -> (String, Value) {
    let mut calls = message_calls(chat, cx);
    assert_eq!(calls.len(), 1, "one call: {calls:?}");
    calls.remove(0)
}

/// One message is one call. A plain send while a turn runs joins it; the
/// queue chord makes it wait. Nothing acts on either afterwards.
#[gpui::test]
fn a_message_sent_while_a_turn_runs_is_one_call(cx: &mut gpui::TestAppContext) {
    let mut chat = Chat::new(cx);
    chat.send("Join it", true, cx);
    let (method, params) = one_call(&mut chat, cx);
    assert_eq!(method, methods::OUTBOX_SEND);
    assert_eq!(params["submit"]["intent"], "join-turn");

    let mut chat = Chat::new(cx);
    chat.queue("Wait for it", cx);
    let (method, params) = one_call(&mut chat, cx);
    assert_eq!(method, methods::OUTBOX_SEND);
    assert_eq!(params["submit"]["intent"], "queue");

    // A steer on this computer's engine is one call too.
    let mut chat = Chat::local(cx);
    chat.composer.update(cx, |c, cx| {
        c.input
            .update(cx, |input, cx| input.set_text("Join it", cx));
        assert!(c.send("Join it".into(), true, true, false, cx));
    });
    let (method, params) = one_call(&mut chat, cx);
    assert_eq!(method, methods::QUEUE_COMMAND);
    assert_eq!(params["command"]["kind"], "steer");
}

#[gpui::test]
fn cloud_model_pick_survives_reopening_and_joins_the_turn(cx: &mut gpui::TestAppContext) {
    let mut chat = Chat::new(cx);
    let target = chat.composer.update(cx, |c, cx| {
        c.pickers.update(cx, |p, cx| {
            p.change_cloud_task_model_for_test("another-model", cx);
        });
        c.native_cloud_target().cloned().unwrap()
    });
    chat.composer = cx.new(|cx| Composer::new(chat.state.clone(), cx));
    chat.composer.update(cx, |c, cx| {
        let config = json!({"agent":"codex","model":"gpt-6.1-sol","runtimeMode":"full-access"});
        c.set_cloud_task(target.clone(), config.clone(), cx);
        // Repeated history refreshes must also preserve the unsent pick.
        c.set_cloud_task(target, config, cx);
    });
    chat.asked(methods::OUTBOX_WATCH, cx);
    chat.send("Follow up", true, cx);
    let (_, message) = chat.handed_over(cx);
    assert_eq!(message.submit.intent, Intent::JoinTurn);
    assert_eq!(message.submit.settings.unwrap().model, "another-model");
}

/// An Intern on this computer's engine takes what is sent while it works
/// into its turn: the engine is asked to steer, never to queue, and nothing
/// waits in the queue or is said about it.
#[gpui::test]
fn a_message_to_a_working_intern_is_a_steer_with_no_queue_row(cx: &mut gpui::TestAppContext) {
    let mut chat = Chat::local(cx);
    chat.state.update(cx, |state, _| {
        state.interns = vec![
            serde_json::from_value(json!({
                "id":"release","revision":1,"status":"active",
                "config":{"name":"Release","purpose":"","homeDeviceId":"here",
                    "repositories":[],"coordinatorModel":{"harness":"codex","model":"gpt-6.1-sol"},
                    "workerDeviceId":"here","maxConcurrentWorkers":1,"maxFollowups":1},
                "coordinatorChatId":"session","previousCoordinatorChats":[],"workers":[],
                "decisions":[]
            }))
            .unwrap(),
        ];
        let now = chrono::Utc::now();
        state.apply_sessions(vec![
            serde_json::from_value(json!({
                "chatId":"session","deviceId":"here","status":"working",
                "startedAt": now, "updatedAt": now,
                "runningSubagents": 0, "backgroundTasks": [],
            }))
            .unwrap(),
        ]);
    });
    chat.composer.update(cx, |c, cx| {
        assert!(c.run_live(cx), "the Intern works");
        c.input
            .update(cx, |input, cx| input.set_text("Do this instead", cx));
        c.submit_for_test(cx);
        // On screen with the key press, before anything was asked.
        let shown = c.state.read(cx).pending_echoes();
        assert_eq!(shown.len(), 1);
        assert!(matches!(&shown[0].parts[0],
            zuse_model::MessagePart::Text { text, .. } if text == "Do this instead"));
    });
    let request = chat.asked(methods::QUEUE_COMMAND, cx);
    let command = &request["params"]["command"];
    assert_eq!(command["kind"], "steer");
    assert_eq!(command["prompt"], "Do this instead");
    chat.answer(&request, json!({"commandId":"c"}), cx);
    while let Some(later) = chat.next(cx) {
        let method = later["method"].as_str().unwrap_or_default();
        assert!(
            ![
                methods::QUEUE_MESSAGE,
                methods::STEER_QUEUED_MESSAGE_NOW,
                methods::QUEUE_COMMAND
            ]
            .contains(&method),
            "nothing follows the steer: {later}"
        );
    }
    assert!(chat.queued(cx).is_empty(), "a steer is no queue row");
    assert_eq!(chat.failure(cx), None);
    assert_eq!(chat.draft(cx), "");
}

fn annotation(note: &str) -> crate::context_items::ContextItem {
    crate::context_items::chat_annotation("session", "Quoted answer", note)
}
fn staged_notes(chat: &Chat, cx: &mut gpui::TestAppContext) -> Vec<String> {
    chat.composer.read_with(cx, |c, cx| {
        let contexts = c.staged_contexts(cx);
        contexts.into_iter().map(|context| context.body).collect()
    })
}

#[gpui::test]
fn cloud_annotations_travel_with_messages(cx: &mut gpui::TestAppContext) {
    for queue in [false, true] {
        let mut chat = Chat::new(cx);
        let note = annotation("Fix this part");
        chat.composer
            .update(cx, |c, cx| c.stage_context(note.clone(), cx));
        chat.send("Please fix it", queue, cx);
        let (request, message) = chat.handed_over(cx);
        assert_eq!(
            message.submit.content.text,
            crate::context_items::with_contexts("Please fix it", &[note.clone()])
        );
        assert!(staged_notes(&chat, cx).is_empty());
        chat.refuse(&request, "cloud_plan_required", cx);
        assert_eq!(chat.draft(cx), "Please fix it");
        assert_eq!(staged_notes(&chat, cx), [note.body]);
    }
}

/// Two messages in a row go in order, each with its own annotation; one that
/// is refused joins the newer draft without replacing it, and holds up
/// nothing behind it.
#[gpui::test]
fn annotations_stay_with_their_own_message(cx: &mut gpui::TestAppContext) {
    let mut chat = Chat::new(cx);
    let (first, second, third) = (annotation("one"), annotation("two"), annotation("three"));
    let prompt = |text: &str, note: &crate::context_items::ContextItem| {
        crate::context_items::with_contexts(text, &[note.clone()])
    };
    let stage =
        |chat: &Chat, note: &crate::context_items::ContextItem, cx: &mut gpui::TestAppContext| {
            chat.composer
                .update(cx, |c, cx| c.stage_context(note.clone(), cx))
        };
    stage(&chat, &first, cx);
    chat.send("First", false, cx);
    stage(&chat, &second, cx);
    chat.send("Second", false, cx);
    assert!(staged_notes(&chat, cx).is_empty());
    let (request, message) = chat.handed_over(cx);
    assert_eq!(message.submit.content.text, prompt("First", &first));
    assert!(chat.next(cx).is_none(), "the second waits for the first");

    stage(&chat, &third, cx);
    chat.composer.update(cx, |c, cx| {
        c.input.update(cx, |input, cx| input.set_text("Third", cx))
    });
    chat.answer(&request, taken(&request["params"]), cx);
    assert_eq!(handed(&mut chat, cx), [prompt("Second", &second)]);
    chat.rows
        .insert(0, refused(&request["params"], "cloud_plan_required"));
    chat.say(cx);
    assert_eq!(chat.draft(cx), "First\n\nThird");
    assert!(staged_notes(&chat, cx).contains(&first.body));
    assert!(staged_notes(&chat, cx).contains(&third.body));
    assert!(chat.failure(cx).unwrap().contains("cloud_plan_required"));
}

#[gpui::test]
fn a_queued_cloud_message_is_in_the_queue_at_once(cx: &mut gpui::TestAppContext) {
    for sent in [true, false] {
        let mut chat = Chat::new(cx);
        chat.queue("and also this", cx);
        // Before anything answers: in the queue, out of the draft.
        assert_eq!(chat.draft(cx), "");
        assert_eq!(chat.queued(cx), ["and also this"]);
        let (request, message) = chat.handed_over(cx);
        if sent {
            chat.take(&request, cx);
            assert_eq!(chat.queued(cx), ["and also this"]);
            // Shown by this app until the server's records know it.
            assert!(chat.state.read_with(cx, |state, _| {
                state
                    .optimistic_queued(&message.submit.message_id)
                    .is_some()
            }));
        } else {
            chat.refuse(&request, "cloud_plan_required", cx);
            assert!(chat.queued(cx).is_empty());
            assert_eq!(chat.draft(cx), "and also this");
        }
    }
}

/// The owner's rule: Send never waits for the computer. Asleep, starting or
/// not loaded yet, the message goes out with the settings on screen.
#[gpui::test]
fn a_sleeping_cloud_task_sends_with_the_access_mode_just_picked(cx: &mut gpui::TestAppContext) {
    let mut chat = Chat::with(
        json!({"agent":"codex","model":"gpt-6.1-sol","runtimeMode":"auto"}),
        cx,
    );
    chat.composer.update(cx, |c, cx| {
        // Its configuration lives on the sleeping computer.
        assert!(c.state.read(cx).configuration_blocked());
        c.set_cloud_task_sleeping(true);
        assert!(
            !c.send_blocked(cx),
            "the task's own saved settings are enough"
        );
        assert!(c.set_cloud_task_permission(SandboxLevel::DangerFullAccess, cx));
    });
    chat.send("Go ahead", false, cx);
    let (request, message) = chat.handed_over(cx);
    let sandbox = |message: &zuse_protocol::methods::outbox::Send| {
        message.submit.settings.as_ref().unwrap().sandbox
    };
    assert_eq!(sandbox(&message), SandboxLevel::DangerFullAccess);
    // A later pick is the next message's; this one keeps its own.
    chat.composer.update(cx, |c, cx| {
        assert!(c.set_cloud_task_permission(SandboxLevel::WorkspaceWrite, cx));
    });
    chat.take(&request, cx);
    chat.send("And then", false, cx);
    assert_eq!(
        sandbox(&chat.handed_over(cx).1),
        SandboxLevel::WorkspaceWrite
    );
}

/// Remove on a queued message that is still on its way is a cancel that
/// keeps nothing: the engine is told to discard it, and when its row goes
/// the text is in no draft.
#[gpui::test]
fn a_removed_queued_message_never_returns_to_the_draft(cx: &mut gpui::TestAppContext) {
    let mut chat = Chat::new(cx);
    chat.send("Not this after all", true, cx);
    let (request, message) = chat.handed_over(cx);
    chat.saved(&request, cx);
    let id = message.submit.message_id.clone();
    let route = chat.composer.read_with(cx, |c, cx| c.route(cx).unwrap());
    let executor = cx.executor();
    let removed = std::rc::Rc::new(std::cell::RefCell::new(None));
    cx.foreground_executor()
        .spawn({
            let (id, removed) = (id.clone(), removed.clone());
            async move {
                let params = json!({"chatId":"session","id":id});
                let reply = route
                    .queue_verb(&executor, methods::REMOVE_QUEUED_MESSAGE, params)
                    .await;
                *removed.borrow_mut() = Some(reply);
            }
        })
        .detach();
    let act = chat.asked(methods::ACT_ON_MESSAGE, cx);
    assert_eq!(act["params"]["messageId"], id.as_str());
    assert_eq!(act["params"]["act"], json!({"verb":"cancel"}));
    assert_eq!(act["params"]["discard"], true);
    chat.answer(&act, json!({"outbox":true}), cx);
    let reply = removed.borrow_mut().take().expect("answered").unwrap();
    assert_eq!(reply["removed"], true);
    // The server confirmed the cancel: the engine's row is simply gone.
    chat.rows.clear();
    chat.say(cx);
    assert_eq!(chat.draft(cx), "");
    assert_eq!(chat.failure(cx), None);
    assert!(
        std::iter::from_fn(|| chat.next(cx)).all(|asked| asked["method"] != methods::OUTBOX_ACK)
    );
}

/// A reply from a form in the chat was never the draft: it leaves the draft
/// and its files alone, and one that is refused joins the draft once.
#[gpui::test]
fn a_form_reply_leaves_the_draft_alone_and_returns_once(cx: &mut gpui::TestAppContext) {
    let mut chat = Chat::new(cx);
    let staged = |chat: &Chat, cx: &mut gpui::TestAppContext| {
        chat.composer.read_with(cx, |c, _| c.staged().len())
    };
    chat.composer.update(cx, |c, cx| {
        c.input
            .update(cx, |input, cx| input.set_text("half written", cx));
        let file = crate::attachments::stage_png_bytes("pasted.png".into(), b"png".to_vec());
        let key = c.current_key.clone();
        c.adopt_staged_attachments(key, vec![file], cx);
        assert!(c.send("Yes".into(), false, false, true, cx));
    });
    let (request, sent) = chat.handed_over(cx);
    assert_eq!(sent.submit.content.text, "Yes");
    assert!(sent.files.is_empty());
    assert_eq!(chat.draft(cx), "half written");
    assert_eq!(staged(&chat, cx), 1);
    chat.refuse(&request, "cloud_plan_required", cx);
    let draft = chat.draft(cx);
    assert_eq!(draft.matches("Yes").count(), 1, "{draft}");
    assert_eq!(draft.matches("half written").count(), 1, "{draft}");
    assert_eq!(staged(&chat, cx), 1);
}

/// A picture with no two pixels alike, `width` by `height`, as a PNG.
fn noisy_png(width: u32, height: u32) -> Vec<u8> {
    let mut seed = 7u32;
    let picture = image::RgbImage::from_fn(width, height, |_, _| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let [r, g, b, _] = seed.to_be_bytes();
        image::Rgb([r, g, b])
    });
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(picture)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    png.into_inner()
}

/// A large picture goes to a cloud computer scaled down, exactly as
/// `shrink_for_cloud` makes it (the limits every cloud upload has had); a
/// small file goes byte for byte.
#[gpui::test]
fn a_large_picture_is_shrunk_before_it_is_uploaded(cx: &mut gpui::TestAppContext) {
    use crate::attachments::{CLOUD_IMAGE_MAX_EDGE, CLOUD_IMAGE_MAX_PIXELS, shrink_for_cloud};
    let mut chat = Chat::new(cx);
    let large = crate::attachments::stage_png_bytes("wide.png".into(), noisy_png(3000, 300));
    let original = large.bytes().to_vec();
    assert!(original.len() > 512 * 1024);
    let small = StagedAttachment::from_file("notes.txt", b"hello".to_vec());
    let expected = chat.composer.update(cx, |c, cx| {
        c.adopt_staged_attachments(c.current_key.clone(), vec![large, small], cx);
        shrink_for_cloud(vec![c.staged()[0].clone()]).remove(0)
    });
    chat.send("Look", false, cx);
    let (request, message) = chat.handed_over(cx);
    let [picture, notes] = &message.files[..] else {
        panic!("two files: {:?}", message.files);
    };
    let sent = std::fs::read(&picture.path).unwrap();
    assert_eq!(sent, expected.bytes());
    assert_eq!(picture.name, expected.name);
    assert!(sent.len() < original.len());
    let shrunk = image::load_from_memory(&sent).unwrap();
    assert!(shrunk.width().max(shrunk.height()) <= CLOUD_IMAGE_MAX_EDGE);
    assert!(u64::from(shrunk.width()) * u64::from(shrunk.height()) <= CLOUD_IMAGE_MAX_PIXELS);
    assert_eq!(std::fs::read(&notes.path).unwrap(), b"hello");
    // Shrinking what was already shrunk changes nothing: a message that
    // comes back and is sent again uploads the very same bytes.
    let again = crate::attachments::stage_png_bytes(picture.name.clone(), sent.clone());
    assert_eq!(shrink_for_cloud(vec![again]).remove(0).bytes(), sent);
    drop(request);
}

/// A file attached to a cloud chat starts uploading at once, with a ring on
/// its chip, and the message that takes it names that upload instead of
/// uploading the file again.
#[gpui::test]
fn a_file_uploads_from_the_moment_it_is_attached(cx: &mut gpui::TestAppContext) {
    let mut chat = Chat::new(cx);
    let ring = |chat: &Chat, cx: &mut gpui::TestAppContext| {
        chat.composer.read_with(cx, |c, cx| {
            let rings = &c.input.read(cx).upload_rings;
            rings.values().next().map(chip::UploadRing::fraction)
        })
    };
    chat.composer.update(cx, |c, cx| {
        let file = StagedAttachment::from_file("notes.txt", b"0123456789".to_vec());
        c.adopt_staged_attachments(c.current_key.clone(), vec![file], cx)
    });
    let prepare = chat.asked(methods::OUTBOX_PREPARE, cx);
    let params = &prepare["params"];
    assert_eq!(params["conversation"]["workspaceId"], "task");
    let path = params["file"]["path"].as_str().unwrap().to_owned();
    assert_eq!(std::fs::read(&path).unwrap(), b"0123456789");
    chat.stream(&prepare, json!({"sent":5,"total":10,"done":false}), cx);
    assert_eq!(ring(&chat, cx), Some(0.5));

    chat.send("Read this", false, cx);
    let (_, message) = chat.handed_over(cx);
    let [file] = &message.files[..] else {
        panic!("one file: {:?}", message.files);
    };
    assert_eq!(file.upload_id.as_deref(), params["uploadId"].as_str());
    assert_eq!(std::fs::read(&file.path).unwrap(), b"0123456789");
    assert_eq!(ring(&chat, cx), None);
}

/// A sent message whose files are still going up says how far they are.
#[gpui::test]
fn a_sent_message_shows_its_upload(cx: &mut gpui::TestAppContext) {
    let mut chat = Chat::new(cx);
    chat.composer.update(cx, |c, cx| {
        let file = StagedAttachment::from_file("notes.txt", b"0123456789".to_vec());
        c.adopt_staged_attachments(c.current_key.clone(), vec![file], cx)
    });
    chat.send("Read this", false, cx);
    let (request, _) = chat.handed_over(cx);
    let mut row = taken(&request["params"]);
    row["uploaded"] = json!(4);
    row["uploadTotal"] = json!(10);
    chat.answer(&request, row.clone(), cx);
    chat.rows = vec![row.clone()];
    chat.say(cx);
    let shown = |chat: &Chat, cx: &mut gpui::TestAppContext| {
        chat.composer
            .read_with(cx, |c, _| c.cloud_uploading_row().is_some())
    };
    assert!(shown(&chat, cx));
    row["uploaded"] = json!(10);
    chat.rows = vec![row.clone()];
    chat.say(cx);
    assert!(!shown(&chat, cx));
    // Its account is not the one open: the composer says it waits.
    let waits = |chat: &Chat, cx: &mut gpui::TestAppContext| {
        chat.composer
            .read_with(cx, |c, _| c.cloud_waiting_row().is_some())
    };
    assert!(!waits(&chat, cx));
    row["waitingFor"] = json!("another-account-open");
    chat.rows = vec![row];
    chat.say(cx);
    assert!(waits(&chat, cx));
}

/// The files past what the computer takes are the ones marked, in order.
#[test]
fn the_files_over_the_limit_are_the_ones_past_it() {
    let files: Vec<_> = ["a", "b", "c"]
        .iter()
        .map(|name| StagedAttachment::from_file(name, vec![0; 10]))
        .collect();
    let over = |limit: AttachmentLimit| {
        let over = limit.over(&files);
        let named = files.iter().filter(|file| over.contains(&file.id));
        named.map(|file| file.name.clone()).collect::<Vec<_>>()
    };
    assert_eq!(
        over(AttachmentLimit {
            files: 2,
            bytes: 100
        }),
        ["c"]
    );
    assert_eq!(
        over(AttachmentLimit {
            files: 3,
            bytes: 15
        }),
        ["b", "c"]
    );
    assert!(
        over(AttachmentLimit {
            files: 3,
            bytes: 30
        })
        .is_empty()
    );
}

/// Editing a waiting message of a cloud chat takes no lease: the save is one
/// edit act that names the revision the message was read at, and a message
/// that changed meanwhile brings the edit back.
#[gpui::test]
fn a_cloud_queue_edit_is_one_act_at_the_revision_it_was_read(cx: &mut gpui::TestAppContext) {
    let mut chat = Chat::new(cx);
    let edit = |chat: &Chat, cx: &mut gpui::TestAppContext| {
        chat.composer.update(cx, |c, cx| {
            c.editing_queued = Some("row".into());
            c.queue_edit_record = Some(crate::queue::CloudRow {
                message: "message".into(),
                input: serde_json::from_value(json!({"text":"old text","asGoal":true})).unwrap(),
                kept: Vec::new(),
            });
            c.queue_edit_revision = Some(3);
            c.queue_edit_chat_id = Some("session".into());
            c.queue_edit_host_device_id = Some("cloud:task".into());
            c.swap_in_queued_draft("old text".into(), Vec::new(), Vec::new(), cx);
            c.input
                .update(cx, |input, cx| input.set_text("new text", cx));
            assert!(c.commit_queue_edit(cx));
        });
    };
    edit(&chat, cx);
    let asked: Vec<Value> = std::iter::from_fn(|| chat.next(cx)).collect();
    let [act] = &asked[..] else {
        panic!("one call, no lease: {asked:?}");
    };
    assert_eq!(act["method"], methods::ACT_ON_MESSAGE);
    let params = &act["params"];
    assert_eq!(params["messageId"], "message");
    assert_eq!(params["act"]["verb"], "edit");
    assert_eq!(params["act"]["revision"], 3);
    assert_eq!(params["act"]["content"]["text"], "new text");
    assert_eq!(params["act"]["content"]["asGoal"], true);
    let receipt = json!({"messageId":"message","state":"accepted","attempt":1,"revision":4});
    chat.answer(act, json!({ "receipt": receipt }), cx);
    chat.composer.read_with(cx, |c, _| {
        assert!(c.editing_queued.is_none() && c.failure.is_none());
    });

    // It changed on another device meanwhile: the edit is back, with why.
    edit(&chat, cx);
    let act = chat.asked(methods::ACT_ON_MESSAGE, cx);
    let refusal = json!({"reason":"message-changed","code":"cloud_message_changed"});
    chat.answer(&act, json!({ "refusal": refusal }), cx);
    chat.composer.read_with(cx, |c, cx| {
        assert_eq!(c.editing_queued.as_deref(), Some("row"));
        assert_eq!(c.input.read(cx).text(), "new text");
        assert!(c.failure.is_some());
    });
}

/// A chat the server does not show says so with the reason's code: it is
/// about no message, so without a reference, and what was read stays.
#[gpui::test]
fn a_chat_the_server_refuses_to_read_says_so(cx: &mut gpui::TestAppContext) {
    let mut chat = Chat::new(cx);
    chat.records = vec![held_for("waits", held::COMPUTER_ASLEEP, 1)];
    chat.say(cx);
    let said = |chat: &Chat, cx: &mut gpui::TestAppContext| -> (Option<String>, bool, usize) {
        chat.composer.read_with(cx, |c, cx| {
            let row = c.cloud_read_refused_row(crate::theme::Theme::of(cx));
            (
                c.cloud_read_refused(),
                row.is_some(),
                c.cloud_records().len(),
            )
        })
    };
    assert_eq!(said(&chat, cx), (None, false, 1));
    chat.refusal =
        json!({"reason":"conversation-unavailable","code":"cloud_task_session_not_registered"});
    chat.say(cx);
    let wanted = "This chat is no longer available. (conversation-unavailable)";
    assert_eq!(said(&chat, cx), (Some(wanted.into()), true, 1));
    chat.refusal = Value::Null;
    chat.say(cx);
    assert_eq!(said(&chat, cx), (None, false, 1));
}

/// A message held as `reason`, placed to run.
fn held_for(id: &str, reason: &str, at: i64) -> Value {
    json!({"messageId":id,"sessionId":"session","state":"held","heldReason":reason,"attempt":1,
        "revision":at,"acceptedAt":at,"intent":"run","origin":"app","input":{"text":id}})
}
fn held_notice(chat: &Chat, cx: &mut gpui::TestAppContext) -> Option<(String, String)> {
    chat.composer.read_with(cx, |c, _| c.cloud_held_notice())
}
fn thinks(chat: &Chat, cx: &mut gpui::TestAppContext) -> bool {
    chat.composer.read_with(cx, |c, _| {
        crate::turn_activity::cloud::command(c.cloud_records(), &[]).is_some()
    })
}

/// A message held for something that does not clear by itself says so under
/// the chat, with the reason's code and the message's reference, and is
/// never only a working line. That is every reason but the everyday waits:
/// also one this app has never heard of.
#[gpui::test]
fn a_message_held_for_a_person_shows_why_with_its_code_and_reference(
    cx: &mut gpui::TestAppContext,
) {
    let mut chat = Chat::new(cx);
    for (reason, title) in [
        (held::PLAN_OR_CREDITS_NEEDED, "A plan or credits are needed"),
        (
            held::COMPUTER_NEEDS_ATTENTION,
            "The computer needs attention",
        ),
        (held::SENDER_ACCESS_CHANGED, "Your access changed"),
    ] {
        chat.records = vec![held_for("held-message", reason, 1)];
        chat.say(cx);
        let (said, more) = held_notice(&chat, cx).expect(reason);
        assert_eq!(said, title);
        let reference = zuse_message_trace::ref_of("held-message");
        assert!(
            more.ends_with(&format!(" ({reason}) Reference: {reference}")),
            "{more}"
        );
        assert!(!thinks(&chat, cx), "{reason}");
    }
    // An everyday wait in front of it does not hide it.
    chat.records = vec![
        held_for("held-message", held::PLAN_OR_CREDITS_NEEDED, 2),
        held_for("waking", held::COMPUTER_WAKING, 1),
    ];
    chat.say(cx);
    assert!(held_notice(&chat, cx).is_some());
}

/// A held reason from a newer server is shown as itself, with its code and
/// reference: never swallowed, never only a working line.
#[gpui::test]
fn a_held_reason_this_app_does_not_know_shows_as_itself(cx: &mut gpui::TestAppContext) {
    let mut chat = Chat::new(cx);
    chat.records = vec![held_for("held-message", "a-reason-from-a-newer-server", 1)];
    chat.say(cx);
    let (said, more) = held_notice(&chat, cx).expect("a notice");
    assert_eq!(
        said,
        "Your message is waiting: a-reason-from-a-newer-server"
    );
    let reference = zuse_message_trace::ref_of("held-message");
    assert!(
        more.ends_with(&format!(
            " (a-reason-from-a-newer-server) Reference: {reference}"
        )),
        "{more}"
    );
    assert!(!thinks(&chat, cx));
}

/// A wait that clears by itself shows no notice: the working line is all
/// there is. Which reasons those are is the shared code table's `waiting`
/// class. A paused queue and a message being edited show in the queue.
#[gpui::test]
fn an_everyday_wait_shows_no_notice(cx: &mut gpui::TestAppContext) {
    use zuse_message_trace::code::{CODES, Class};
    let mut chat = Chat::new(cx);
    let waits: Vec<&str> = held::ALL
        .into_iter()
        .filter(|reason| {
            let listed = CODES.iter().find(|listed| listed.code == *reason);
            listed.is_some_and(|listed| listed.class == Class::Waiting)
        })
        .collect();
    for everyday in [
        held::COMPUTER_ASLEEP,
        held::COMPUTER_WAKING,
        held::COMPUTER_UPDATING,
        held::TURN_RUNNING,
    ] {
        assert!(waits.contains(&everyday), "{everyday}");
    }
    for reason in waits {
        chat.records = vec![held_for("waits", reason, 1)];
        chat.say(cx);
        assert_eq!(held_notice(&chat, cx), None, "{reason}");
        assert!(thinks(&chat, cx), "{reason}");
    }
    for queue in [held::PAUSED_BY_PERSON, held::BEING_EDITED] {
        chat.records = vec![held_for("waits", queue, 1)];
        chat.say(cx);
        assert_eq!(held_notice(&chat, cx), None, "{queue}");
    }
}

/// The chat's own settings, as the server has them.
fn own_settings() -> Value {
    json!({"sessionId":"session","revision":3,"settings":{"harness":"codex",
        "model":"gpt-6.1-sol","reasoning":"high","sandbox":"workspace-write"}})
}
fn pick(chat: &Chat, model: &str, cx: &mut gpui::TestAppContext) {
    chat.composer.update(cx, |c, cx| {
        c.pickers
            .update(cx, |p, cx| p.change_cloud_task_model_for_test(model, cx))
    });
}
fn picked(chat: &Chat, cx: &mut gpui::TestAppContext) -> Option<String> {
    chat.composer
        .read_with(cx, |c, cx| c.pickers.read(cx).cloud_task_choice()?.model)
}

/// A message joined the running turn with a model that is not available: it
/// ran on the chat's own. The line goes under that message only, nothing
/// is said over the composer, and the picker shows the model the chat uses.
#[gpui::test]
fn a_model_the_chat_did_not_take_is_said_under_the_message_and_left(cx: &mut gpui::TestAppContext) {
    let mut chat = Chat::new(cx);
    chat.settings = own_settings();
    chat.say(cx);
    pick(&chat, "gone", cx);
    chat.send("Use this", false, cx);
    let (request, message) = chat.handed_over(cx);
    assert_eq!(message.submit.settings.unwrap().model, "gone");
    chat.saved(&request, cx);
    assert_eq!(picked(&chat, cx).as_deref(), Some("gone"), "still sending");
    let ran = |id: &str| {
        json!({"messageId":id,"sessionId":"session","state":"running","attempt":1,
            "revision":1,"acceptedAt":1,"startedAt":1,"input":{"text":"Use this"}})
    };
    let id = message.submit.message_id;
    let mut kept = ran(&id);
    kept["settingsKept"] = json!("a-word-of-a-later-server");
    chat.rows.clear();
    chat.records = vec![ran("another"), kept];
    chat.say(cx);
    assert_eq!(picked(&chat, cx).as_deref(), Some("gpt-6.1-sol"));
    let said = chat
        .state
        .read_with(cx, |state, _| state.message_notes.clone());
    let kept = crate::state::MessageNote {
        settings_kept: true,
        failed: None,
    };
    assert_eq!(said, HashMap::from([(id, kept)]));
    chat.composer
        .update(cx, |c, _| assert!(c.cloud_notices().is_empty()));
    assert_eq!(chat.failure(cx), None);
    // The record stays in what is read: a later pick is not undone by it.
    pick(&chat, "newer", cx);
    chat.say(cx);
    assert_eq!(picked(&chat, cx).as_deref(), Some("newer"));
}

/// The pick made while that message was on its way is this person's next
/// choice, and stays.
#[gpui::test]
fn a_pick_made_after_the_message_stays_when_the_chat_kept_its_model(cx: &mut gpui::TestAppContext) {
    let mut chat = Chat::new(cx);
    chat.settings = own_settings();
    chat.say(cx);
    pick(&chat, "gone", cx);
    chat.send("Use this", false, cx);
    let (request, message) = chat.handed_over(cx);
    chat.saved(&request, cx);
    pick(&chat, "newer", cx);
    chat.rows.clear();
    chat.records = vec![
        json!({"messageId":message.submit.message_id,"sessionId":"session",
        "state":"running","attempt":1,"revision":1,"acceptedAt":1,"startedAt":1,
        "settingsKept":"model-unavailable","input":{"text":"Use this"}}),
    ];
    chat.say(cx);
    assert_eq!(picked(&chat, cx).as_deref(), Some("newer"));
}

/// An Intern's picker shows its chat's row: that goes back too.
#[gpui::test]
fn an_interns_picker_goes_back_to_the_model_its_chat_kept(cx: &mut gpui::TestAppContext) {
    let chat = Chat::local(cx);
    let row = |cx: &mut gpui::TestAppContext| {
        chat.state
            .read_with(cx, |state, _| state.selected_chat_row()?.config.clone())
            .expect("the chat has settings")
    };
    let kept = row(cx);
    let mut named = kept.clone();
    named.model = Some("gone".into());
    chat.state.update(cx, |state, cx| {
        let patch = zuse_protocol::ChatConfigPatch::between(Some(&kept), named.clone());
        state.stage_chat_configuration(patch, kept.clone(), cx);
    });
    assert_eq!(row(cx), named);
    chat.composer.update(cx, |c, cx| {
        c.pickers
            .update(cx, |p, cx| p.cloud_settings_kept(&named, Some(&kept), cx))
    });
    assert_eq!(row(cx), kept);
}

struct Window(Entity<Composer>);
impl Render for Window {
    fn render(&mut self, _: &mut gpui::Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.0.clone())
    }
}

/// Copy diagnostics on a failed message, clicked: its workspace, its id and
/// the app's log, and nothing private that was in it.
#[gpui::test]
fn copy_diagnostics_on_a_failed_message_copies_nothing_private(cx: &mut gpui::TestAppContext) {
    let (dir, _) = crate::composer::tests::composer_focus_window(cx);
    crate::diagnostics::click::private_log(dir.path());
    let mut chat = Chat::new(cx);
    cx.update(gpui_tokio::init);
    let mut record = failed("m1", 1);
    record["input"]["text"] = json!("launch the penguin");
    record["startedAt"] = json!(1);
    chat.records = vec![record];
    chat.say(cx);
    let (_, cx) = cx.add_window_view(|_, _| Window(chat.composer.clone()));
    cx.simulate_resize(gpui::size(px(1200.), px(800.)));
    let copied = crate::diagnostics::click::copied("copy-cloud-message-diagnostics", cx);
    assert!(copied.contains("workspace: task"), "{copied}");
    assert!(copied.contains("message: m1"), "{copied}");
}

/// An answer to a form the agent showed is a message like any other in every
/// chat: a cloud chat, an Intern on a cloud computer, a chat or an Intern on
/// this computer. The draft stays, and one press is one message.
#[gpui::test]
fn a_forms_answer_goes_out_in_every_kind_of_chat(cx: &mut gpui::TestAppContext) {
    use crate::transcript::{Transcript, shown_form};
    for (kind, open) in [
        (
            "cloud chat",
            Chat::new as fn(&mut gpui::TestAppContext) -> Chat,
        ),
        ("on a cloud computer", Chat::connected),
        ("on this computer", Chat::local),
    ] {
        let mut chat = open(cx);
        let rows = serde_json::from_value(shown_form::rows()).unwrap();
        chat.state
            .update(cx, |state, _| state.apply_transcript(rows));
        chat.composer.update(cx, |c, cx| {
            c.input
                .update(cx, |input, cx| input.set_text("half a thought", cx))
        });
        let transcript = cx.new(|cx| Transcript::new(chat.state.clone(), cx));
        let composer = chat.composer.clone();
        let _events = cx.update(|cx| {
            cx.subscribe(&transcript, move |transcript, event, cx| {
                composer.update(cx, |c, cx| c.on_transcript_event(&transcript, event, cx))
            })
        });
        let window = shown_form::window(&transcript, cx);
        assert!(shown_form::submit(window), "{kind}");
        shown_form::submit(window);
        let mut sent = 0;
        while let Some(request) = chat.next(cx) {
            let words = "Which month do you like? June";
            sent += usize::from(request.to_string().contains(words));
            if request["method"] == methods::OUTBOX_SEND {
                chat.answer(&request, taken(&request["params"]), cx);
            }
        }
        assert_eq!(sent, 1, "{kind}");
        assert_eq!(chat.draft(cx), "half a thought", "{kind}");
    }
}
