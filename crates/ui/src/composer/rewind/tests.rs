use super::*;
use crate::state::EngineHandle;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use zuse_protocol::attachment_mentions::attachment_mention_link;
use zuse_rpc::{RpcReply, RpcService};

const CHAT: &str = "chat";
const PATH: &str = "/data/uploads/ab12cd34-notes.md";

/// The chat's computer: it answers what it is told to and keeps the asks.
#[derive(Default)]
struct Host {
    preview: Mutex<Value>,
    fails: Mutex<Option<&'static str>>,
    file_gone: bool,
    asked: Mutex<Vec<(String, Value)>>,
}

#[async_trait::async_trait]
impl RpcService for Host {
    async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
        use base64::Engine as _;
        if method == methods::READ_ATTACHMENT_CHUNK {
            if self.file_gone {
                return Err(RpcError::Failed(zuse_protocol::ATTACHMENT_NOT_FOUND.into()));
            }
            assert_eq!(params["path"], PATH);
            return RpcReply::value(&json!({
                "name": "ab12cd34-notes.md",
                "mimeType": "text/markdown",
                "data": base64::engine::general_purpose::STANDARD.encode("# Notes"),
                "nextOffset": 7,
                "done": true,
            }));
        }
        self.asked.lock().unwrap().push((method.into(), params));
        if let Some(error) = *self.fails.lock().unwrap() {
            return Err(RpcError::Failed(error.into()));
        }
        match method {
            PREVIEW_REWIND => RpcReply::value(&*self.preview.lock().unwrap()),
            _ => RpcReply::value(&json!({})),
        }
    }
}

impl Host {
    fn that_would(preview: Value) -> Self {
        Self {
            preview: Mutex::new(preview),
            ..Default::default()
        }
    }

    fn asked(&self) -> Vec<String> {
        let asked = self.asked.lock().unwrap();
        asked.iter().map(|(method, _)| method.clone()).collect()
    }
}

fn entry(id: &str, role: &str, text: &str) -> zuse_doc::SessionMessageEntry {
    serde_json::from_value(json!({
        "id": id, "role": role, "createdAt": 1, "deviceId": "local",
        "parts": [{"kind": "text", "id": format!("{id}-text"), "text": text}],
    }))
    .unwrap()
}

struct Desk {
    runtime: tokio::runtime::Runtime,
    state: Entity<AppState>,
    composer: Entity<Composer>,
}

impl Desk {
    /// A chat on this computer with two messages sent; the second has a file.
    fn new(host: &Arc<Host>, cx: &mut gpui::TestAppContext) -> Self {
        cx.update(|cx| cx.set_global(Theme::dark()));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let engine = {
            let _entered = runtime.enter();
            EngineHandle::from_test_client(zuse_rpc::memory_client(host.clone()))
                .with_test_capabilities(&[zuse_protocol::rewind::CAPABILITY])
        };
        let chat = serde_json::from_value(json!({
            "id": CHAT, "deviceId": "local", "title": null, "archived": false,
            "cwd": "/work", "branch": null, "checkoutId": null, "config": null,
            "lastMessagePreview": null, "lastMessageAt": null,
            "createdAt": "2026-11-23T11:00:00Z",
        }))
        .unwrap();
        let link = attachment_mention_link(1, Some("notes.md"));
        let second = zuse_protocol::message_attachments::with_attachments(
            &format!("Read {link} again"),
            &[PATH.to_owned()],
        );
        let state = cx.new(|_| {
            let mut state = AppState::new();
            state.local_device_id = Some("local".into());
            state.apply_chats(vec![chat]);
            state.selected_chat = Some(CHAT.into());
            state.set_test_engine(engine);
            state.apply_transcript(vec![
                entry("first", "user", "Hello"),
                entry("reply", "assistant", "Hi"),
                entry("second", "user", &second),
                entry("work", "assistant", "Done"),
            ]);
            state
        });
        let composer = cx.new(|cx| Composer::new(state.clone(), cx));
        let desk = Self {
            runtime,
            state,
            composer,
        };
        desk.settle(cx);
        desk
    }

    fn settle(&self, cx: &gpui::TestAppContext) {
        for _ in 0..20 {
            cx.run_until_parked();
            self.runtime.block_on(tokio::task::yield_now());
        }
        cx.run_until_parked();
    }

    fn edit(&self, message: &str, cx: &mut gpui::TestAppContext) {
        let _entered = self.runtime.enter();
        self.composer
            .update(cx, |composer, cx| composer.edit_from_here(message, cx));
        self.settle(cx);
    }

    fn answer(&self, restore: bool, cx: &mut gpui::TestAppContext) {
        let _entered = self.runtime.enter();
        self.composer.update(cx, |composer, cx| {
            let question = composer.rewind.question.as_ref().expect("a question");
            let going = question.going.clone();
            composer.go_back(going, restore, cx)
        });
        self.settle(cx);
    }

    fn type_text(&self, text: &str, cx: &mut gpui::TestAppContext) {
        self.composer.update(cx, |composer, cx| {
            composer
                .input
                .update(cx, |input, cx| input.set_text(text, cx))
        });
        cx.run_until_parked();
    }

    fn text(&self, cx: &gpui::TestAppContext) -> String {
        cx.read(|cx| self.composer.read(cx).input.read(cx).text().to_owned())
    }

    fn files(&self, cx: &gpui::TestAppContext) -> Vec<String> {
        cx.read(|cx| {
            let files = self.composer.read(cx).drafts.files(CHAT);
            files.iter().map(|file| file.name.clone()).collect()
        })
    }

    fn asks(&self, cx: &gpui::TestAppContext) -> bool {
        cx.read(|cx| self.composer.read(cx).rewind.question.is_some())
    }

    /// What the chat's computer syncs once it went back.
    fn went_back(&self, cx: &mut gpui::TestAppContext) -> RewindMark {
        let mark = cx.read(|cx| {
            let returned = self.composer.read(cx).rewind.returned.get(CHAT);
            RewindMark {
                id: returned.expect("a returned message").rewind.clone(),
                after: Some("reply".into()),
                removed: 1,
                files: false,
            }
        });
        self.state.update(cx, |state, cx| {
            state.transcript.truncate(2);
            state.transcript_replayed = true;
            state.rewind = Some(mark.clone());
            cx.notify();
        });
        mark
    }

    fn undo(&self, mark: RewindMark, cx: &mut gpui::TestAppContext) {
        let _entered = self.runtime.enter();
        self.composer
            .update(cx, |composer, cx| composer.undo_going_back(mark, cx));
        self.settle(cx);
    }

    fn undo_offered(&self, cx: &mut gpui::TestAppContext) -> bool {
        self.composer.update(cx, |composer, cx| {
            let theme = Theme::dark();
            composer.rewind_row(&theme, cx).is_some()
        })
    }
}

fn nothing_to_ask() -> Value {
    json!({"stopsWork": false, "files": {"state": "unchanged"}})
}

#[gpui::test]
fn with_nothing_to_decide_the_message_is_the_draft_again(cx: &mut gpui::TestAppContext) {
    let host = Arc::new(Host::that_would(nothing_to_ask()));
    let desk = Desk::new(&host, cx);
    desk.edit("second", cx);

    assert!(!desk.asks(cx));
    assert_eq!(host.asked(), [PREVIEW_REWIND, REWIND_CHAT]);
    let asked = host.asked.lock().unwrap();
    assert_eq!(asked[1].1["messageId"], "second");
    assert_eq!(asked[1].1["restoreFiles"], false);
    assert_eq!(asked[1].1["targetDeviceId"], "local");
    let link = attachment_mention_link(1, Some("notes.md"));
    assert_eq!(desk.text(cx), format!("Read {link} again"));
    assert_eq!(desk.files(cx), ["notes.md"]);
    cx.read(|cx| assert_eq!(desk.state.read(cx).going_back_to, None));
}

#[gpui::test]
fn changed_files_or_running_work_are_asked_about_first(cx: &mut gpui::TestAppContext) {
    for (preview, restore) in [
        (
            json!({"stopsWork": false, "files": {"state": "changed", "count": 1, "files": [
                {"path": "a.rs", "status": "M", "additions": 2, "deletions": 1}
            ]}}),
            true,
        ),
        (
            json!({"stopsWork": true, "files": {"state": "unchanged"}}),
            false,
        ),
        (
            json!({"stopsWork": false, "files": {"state": "unavailable", "reason": "shared"}}),
            false,
        ),
    ] {
        let host = Arc::new(Host::that_would(preview));
        let desk = Desk::new(&host, cx);
        desk.edit("second", cx);
        assert!(desk.asks(cx));
        assert_eq!(host.asked(), [PREVIEW_REWIND], "nothing changes unasked");
        assert_eq!(desk.text(cx), "");

        desk.answer(restore, cx);
        assert!(!desk.asks(cx));
        let asked = host.asked.lock().unwrap();
        assert_eq!(asked[1].0, REWIND_CHAT);
        assert_eq!(asked[1].1["restoreFiles"], restore);
    }
}

#[gpui::test]
fn what_was_being_written_stays_below_and_undo_leaves_only_it(cx: &mut gpui::TestAppContext) {
    let host = Arc::new(Host::that_would(nothing_to_ask()));
    let desk = Desk::new(&host, cx);
    // The draft has a file numbered 1 of its own.
    desk.composer.update(cx, |composer, _| {
        let own = StagedAttachment::from_file("own.txt", b"own".to_vec());
        composer.drafts.stage(CHAT, vec![own], Some(""));
    });
    let own = format!("See {}", attachment_mention_link(1, Some("own.txt")));
    desk.type_text(&own, cx);

    desk.edit("second", cx);
    let notes = attachment_mention_link(2, Some("notes.md"));
    assert_eq!(desk.text(cx), format!("Read {notes} again\n\n{own}"));
    assert_eq!(desk.files(cx), ["own.txt", "notes.md"]);

    let mark = desk.went_back(cx);
    assert!(desk.undo_offered(cx));
    desk.undo(mark, cx);
    assert_eq!(host.asked().last().unwrap(), UNDO_REWIND);
    assert_eq!(desk.text(cx), own);
    assert_eq!(desk.files(cx), ["own.txt"]);
}

#[gpui::test]
fn undo_never_takes_a_message_that_was_changed(cx: &mut gpui::TestAppContext) {
    let host = Arc::new(Host::that_would(nothing_to_ask()));
    let desk = Desk::new(&host, cx);
    desk.edit("second", cx);
    let mark = desk.went_back(cx);
    desk.type_text("Something better", cx);
    desk.undo(mark, cx);
    assert_eq!(desk.text(cx), "Something better");
}

#[gpui::test]
fn undo_after_going_back_twice_takes_both_messages_out(cx: &mut gpui::TestAppContext) {
    let host = Arc::new(Host::that_would(nothing_to_ask()));
    let desk = Desk::new(&host, cx);
    desk.type_text("Mine", cx);
    desk.edit("second", cx);
    desk.went_back(cx);
    desk.edit("first", cx);
    assert!(desk.text(cx).starts_with("Hello\n\nRead "));
    let mark = desk.went_back(cx);
    desk.undo(mark, cx);
    assert_eq!(desk.text(cx), "Mine");
    assert!(desk.files(cx).is_empty());
}

#[gpui::test]
fn undo_leaves_a_queued_message_being_edited_alone(cx: &mut gpui::TestAppContext) {
    let host = Arc::new(Host::that_would(nothing_to_ask()));
    let desk = Desk::new(&host, cx);
    desk.type_text("Mine", cx);
    desk.edit("second", cx);
    let mark = desk.went_back(cx);
    desk.composer.update(cx, |composer, cx| {
        composer.swap_in_queued_draft("Queued".into(), vec![], vec![], cx)
    });
    desk.type_text("Queued, changed", cx);
    desk.undo(mark, cx);
    assert_eq!(desk.text(cx), "Queued, changed");
    let own = desk
        .composer
        .update(cx, |composer, _| composer.drafts.return_editor(CHAT));
    assert_eq!(own.as_deref(), Some("Mine"));
    assert!(desk.files(cx).is_empty());
}

#[gpui::test]
fn undo_takes_the_notes_of_the_message_too(cx: &mut gpui::TestAppContext) {
    let host = Arc::new(Host::that_would(nothing_to_ask()));
    let desk = Desk::new(&host, cx);
    let note = |body| crate::comments::ReviewComment::file("src/main.rs", 7, body);
    desk.state.update(cx, |state, _| {
        state.add_review_comment(CHAT, note("mine"));
    });
    let quote = crate::context_items::chat_annotation(CHAT, "Quoted", "is this right?");
    let sent = crate::comments::with_comments("Look", &[note("sent")]);
    let sent = crate::context_items::with_contexts(&sent, &[quote]);
    let staged = |cx: &gpui::TestAppContext| {
        cx.read(|cx| {
            let state = desk.state.read(cx);
            let notes = state.review_comments(CHAT).iter();
            let notes: Vec<_> = notes.map(|it| it.body.clone()).collect();
            (notes, state.context_items(CHAT).len())
        })
    };
    desk.composer.update(cx, |composer, cx| {
        let take = DraftTake::from_prompt(&sent, vec![], "second");
        composer.place_message(take, CHAT, "r1".into(), cx);
    });
    assert_eq!(staged(cx), (vec!["mine".into(), "sent".into()], 1));
    desk.composer.update(cx, |composer, cx| {
        composer.withdraw_message(CHAT, "r1", cx);
    });
    assert_eq!(staged(cx), (vec!["mine".into()], 0));
    assert_eq!(desk.text(cx), "");
}

#[gpui::test]
fn an_answer_lost_on_the_way_never_loses_the_message(cx: &mut gpui::TestAppContext) {
    let shared = json!({"stopsWork": true, "files": {"state": "unchanged"}});
    let host = Arc::new(Host::that_would(shared));
    let desk = Desk::new(&host, cx);
    desk.edit("second", cx);
    // How a computer in between reports that the chat's own went quiet.
    *host.fails.lock().unwrap() = Some("transport: no reply from device studio within 20s");
    desk.answer(false, cx);
    assert!(desk.text(cx).starts_with("Read "));
    assert_eq!(desk.files(cx), ["notes.md"]);
}

#[gpui::test]
fn a_message_just_sent_is_gone_once_the_chat_went_back(cx: &mut gpui::TestAppContext) {
    let host = Arc::new(Host::default());
    let desk = Desk::new(&host, cx);
    desk.state.update(cx, |state, cx| {
        let sent = entry("third", "user", "Just sent");
        state.push_echo(CHAT, sent.clone());
        assert!(!state.holds_message("third"), "still on its way");
        let mut entries = state.transcript.clone();
        let before = entries.clone();
        entries.push(sent);
        state.apply_transcript(entries);
        assert!(state.holds_message("third"));
        let update = serde_json::from_value(json!({
            "reset": before,
            "rewind": {"id": "r1", "after": "work", "removed": 1, "files": false},
        }))
        .unwrap();
        state.receive_transcript_update(update, cx).unwrap();
        assert!(state.pending_echoes().is_empty());
        assert_eq!(state.transcript.len(), 4);
    });
}

#[gpui::test]
fn undo_ends_once_something_new_is_in_the_chat(cx: &mut gpui::TestAppContext) {
    let host = Arc::new(Host::that_would(nothing_to_ask()));
    let desk = Desk::new(&host, cx);
    desk.edit("second", cx);
    desk.went_back(cx);
    assert!(desk.undo_offered(cx));
    desk.state.update(cx, |state, _| {
        state
            .transcript
            .push(entry("third", "user", "Something new"))
    });
    assert!(!desk.undo_offered(cx));
}

#[gpui::test]
fn a_refusal_changes_nothing_and_says_why(cx: &mut gpui::TestAppContext) {
    let host = Arc::new(Host::that_would(nothing_to_ask()));
    let desk = Desk::new(&host, cx);
    desk.type_text("My draft", cx);
    *host.fails.lock().unwrap() = Some("Unarchive this chat first.");
    desk.edit("second", cx);
    assert_eq!(host.asked(), [PREVIEW_REWIND]);
    assert_eq!(desk.text(cx), "My draft");
    cx.read(|cx| {
        let said = crate::toast::messages(cx);
        assert_eq!(said.len(), 1);
        assert!(said[0].contains("Unarchive this chat first."), "{said:?}");
        assert_eq!(desk.state.read(cx).going_back_to, None);
    });
}

#[gpui::test]
fn a_file_that_is_gone_stays_on_the_draft_and_says_so(cx: &mut gpui::TestAppContext) {
    let host = Arc::new(Host {
        file_gone: true,
        ..Host::that_would(nothing_to_ask())
    });
    let desk = Desk::new(&host, cx);
    desk.edit("second", cx);
    assert!(desk.text(cx).starts_with("Read "));
    assert_eq!(desk.files(cx), ["notes.md"]);
    cx.read(|cx| {
        let files = desk.composer.read(cx).drafts.files(CHAT);
        assert!(files[0].missing().is_some());
    });
}

#[gpui::test]
fn only_a_chat_its_computer_can_change_offers_it(cx: &mut gpui::TestAppContext) {
    let host = Arc::new(Host::default());
    let desk = Desk::new(&host, cx);
    desk.state.update(cx, |state, _| {
        assert!(state.can_go_back());
        state.hosted_on_cloud_computer = true;
        assert!(!state.can_go_back());
        state.hosted_on_cloud_computer = false;
        state.chats[0].archived = true;
        assert!(!state.can_go_back());
        state.chats[0].archived = false;
        // An older Zuse on another computer.
        state.chats[0].device_id = "older".into();
        assert!(!state.can_go_back());
    });
}
