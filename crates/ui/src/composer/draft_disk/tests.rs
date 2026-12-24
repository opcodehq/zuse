use super::*;
use crate::attachments;
use gpui::{AppContext as _, TestAppContext};

/// One run of the app over the data folder `root`.
fn launch(root: &Path, cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_base::init(cx);
        crate::submit::started_again(cx);
        cx.set_global(crate::theme::Theme::dark());
        crate::settings::init(crate::settings::UiSettings::default(), root, cx);
        init(root, cx);
    });
}

fn home(workspace: &str) -> Home {
    Home {
        account: "ana".into(),
        workspace: workspace.into(),
        computer: String::new(),
    }
}

/// `workspace`'s composer, showing `chat` (or a new chat), once its draft
/// was read.
fn open(workspace: &str, chat: Option<&str>, cx: &mut TestAppContext) -> Entity<Composer> {
    let state = cx.new(|_| {
        let mut state = AppState::new();
        state.draft_home = Some(home(workspace));
        state.selected_chat = chat.map(str::to_owned);
        state
    });
    let composer = cx.new(|cx| Composer::new(state, cx));
    composer.update(cx, |composer, cx| {
        composer.on_state_changed(cx);
        composer.sync_draft_disk(cx);
    });
    cx.run_until_parked();
    composer
}

fn select(composer: &Entity<Composer>, chat: Option<&str>, cx: &mut TestAppContext) {
    let state = composer.read_with(cx, |composer, _| composer.state.clone());
    state.update(cx, |state, cx| {
        state.selected_chat = chat.map(str::to_owned);
        cx.notify();
    });
    cx.run_until_parked();
}

fn write(composer: &Entity<Composer>, text: &str, cx: &mut TestAppContext) {
    composer.update(cx, |composer, cx| {
        composer
            .input
            .update(cx, |input, cx| input.set_text(text, cx))
    });
}

fn attach(composer: &Entity<Composer>, file: StagedAttachment, cx: &mut TestAppContext) {
    composer.update(cx, |composer, cx| {
        let key = composer.current_key.clone();
        composer.adopt_staged_attachments(key, vec![file], cx)
    });
}

/// Typing rests long enough to be saved.
fn rest(cx: &mut TestAppContext) {
    cx.run_until_parked();
    cx.executor().advance_clock(SAVE_AFTER);
    cx.run_until_parked();
}

fn text(composer: &Entity<Composer>, cx: &mut TestAppContext) -> String {
    composer.read_with(cx, |composer, cx| composer.input.read(cx).text().to_owned())
}

fn staged(composer: &Entity<Composer>, cx: &mut TestAppContext) -> Vec<StagedAttachment> {
    composer.read_with(cx, |composer, _| composer.staged().to_vec())
}

/// The drafts on disk.
fn records(root: &Path) -> usize {
    draft_folders(&root.join(DIRECTORY))
        .iter()
        .filter(|draft| draft.join(FILE).exists() && !draft.join(SENDING).exists())
        .count()
}
/// The messages on disk that this computer's engine has yet to say it took.
fn messages(root: &Path) -> usize {
    left_messages(&root.join(DIRECTORY), &HashSet::new()).len()
}

#[gpui::test]
fn a_new_chat_draft_comes_back_after_a_crash(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let notes = dir.path().join("notes.md");
    std::fs::write(&notes, b"attached from disk").unwrap();
    let pasted = attachments::stage_png_bytes("pasted.png".into(), b"only in the draft".to_vec());

    launch(dir.path(), cx);
    // Never closed, so nothing but the pause in typing saves it.
    let _crashed = {
        let composer = open("work", None, cx);
        write(&composer, "Compare these with the ", cx);
        attach(&composer, attachments::stage_file(&notes).unwrap(), cx);
        attach(&composer, pasted, cx);
        composer.update(cx, |composer, cx| {
            composer.stage_appshot(crate::appshots::tests::shot(), cx);
        });
        rest(cx);
        composer
    };

    launch(dir.path(), cx);
    let composer = open("work", None, cx);
    assert_eq!(text(&composer, cx), "Compare these with the ");
    let files = staged(&composer, cx);
    assert_eq!(
        files.iter().map(|file| file.bytes()).collect::<Vec<_>>(),
        [&b"attached from disk"[..], b"only in the draft"]
    );
    assert!(files[1].image().is_some());
    composer.read_with(cx, |composer, _| {
        assert_eq!(
            composer.drafts.original_name(&files[1].id).unwrap(),
            "pasted.png"
        );
        assert_eq!(composer.staged_appshots()[0].app_name, "Safari & Notes");
    });
}

#[gpui::test]
fn each_chat_and_workspace_gets_its_own_draft_back(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    launch(dir.path(), cx);
    let work = open("work", Some("one"), cx);
    write(&work, "for one", cx);
    select(&work, Some("two"), cx);
    write(&work, "for two", cx);
    let private = open("home", None, cx);
    write(&private, "for home", cx);
    // Closed right after the last key, before the pause that saves.
    drop((work, private));
    cx.run_until_parked();

    launch(dir.path(), cx);
    let work = open("work", None, cx);
    assert_eq!(text(&work, cx), "");
    select(&work, Some("two"), cx);
    assert_eq!(text(&work, cx), "for two");
    select(&work, Some("one"), cx);
    assert_eq!(text(&work, cx), "for one");
    let private = open("home", None, cx);
    assert_eq!(text(&private, cx), "for home");
}

#[gpui::test]
fn a_file_that_is_gone_stays_on_the_draft_and_says_so(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (gone, changed) = (dir.path().join("gone.csv"), dir.path().join("changed.csv"));
    std::fs::write(&gone, b"1,2,3").unwrap();
    std::fs::write(&changed, b"1,2,3").unwrap();
    launch(dir.path(), cx);
    let composer = open("work", Some("chat"), cx);
    write(&composer, "Plot these", cx);
    for path in [&gone, &changed] {
        attach(&composer, attachments::stage_file(path).unwrap(), cx);
    }
    drop(composer);
    cx.run_until_parked();
    std::fs::remove_file(&gone).unwrap();
    std::fs::write(&changed, b"4,5,6").unwrap();

    launch(dir.path(), cx);
    let composer = open("work", Some("chat"), cx);
    let why: Vec<_> = staged(&composer, cx)
        .iter()
        .map(|file| (file.name.clone(), file.missing().map(|missing| missing.why)))
        .collect();
    assert_eq!(
        why,
        [
            ("gone.csv".to_owned(), Some(MissingReason::Gone)),
            ("changed.csv".to_owned(), Some(MissingReason::Changed)),
        ]
    );
    composer.update(cx, |composer, cx| {
        let shown = composer.visible_failure().unwrap();
        assert!(shown.contains("gone.csv is no longer where"), "{shown}");
        // It can't go out without the file it is about.
        composer.submit_for_test(cx);
        assert!(composer.visible_failure().unwrap().contains("gone.csv"));
        assert_eq!(composer.input.read(cx).text(), "Plot these");
        assert_eq!(composer.staged().len(), 2);
    });
    rest(cx);
    drop(composer);
    cx.run_until_parked();

    // Put back as it was, it is simply there again.
    std::fs::write(&gone, b"1,2,3").unwrap();
    launch(dir.path(), cx);
    let composer = open("work", Some("chat"), cx);
    assert_eq!(staged(&composer, cx)[0].bytes(), b"1,2,3");
}

#[gpui::test]
fn a_sent_draft_leaves_the_disk_once_the_send_settles(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    launch(dir.path(), cx);
    let composer = open("work", Some("chat"), cx);
    write(&composer, "Ship it", cx);
    rest(cx);
    let take = composer.update(cx, |composer, cx| {
        let take = composer.take_draft("Ship it".into(), false, cx);
        composer
            .input
            .update(cx, |input, cx| input.set_text("", cx));
        take
    });
    rest(cx);
    assert_eq!(records(dir.path()), 1, "a crash mid-send must not lose it");
    drop(take);
    rest(cx);
    assert_eq!(records(dir.path()), 0);
}

/// Once a message is saved it comes back by itself after a restart. From
/// then on its draft is off the disk, however long the message is on its
/// way, or a crash would show the text twice: sent, and waiting to be sent.
#[gpui::test]
fn a_crash_while_a_message_is_on_its_way_shows_it_once(cx: &mut TestAppContext) {
    use super::super::cloud::test_chat::{Chat, taken};
    use serde_json::json;
    use zuse_protocol::methods;
    let written = |chat: &Chat, cx: &mut TestAppContext| {
        write(&chat.composer, "Ship it", cx);
        chat.wait(SAVE_AFTER, cx);
    };
    let open = |cloud: bool, cx: &mut TestAppContext| {
        let chat = if cloud {
            Chat::new(cx)
        } else {
            Chat::local(cx)
        };
        chat.state
            .update(cx, |state, _| state.draft_home = Some(home("work")));
        chat.composer
            .update(cx, |composer, cx| composer.sync_draft_disk(cx));
        chat.settle(cx);
        chat
    };
    for cloud in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        launch(dir.path(), cx);
        let mut chat = open(cloud, cx);
        written(&chat, cx);
        assert_eq!(records(dir.path()), 1);
        chat.send("Ship it", false, cx);
        let method = if cloud {
            methods::OUTBOX_SEND
        } else {
            methods::QUEUE_COMMAND
        };
        let request = chat.asked(method, cx);
        // A crash now has one of the two: the message for a cloud chat,
        // which the next run hands over again, the draft for a local one.
        chat.wait(SAVE_AFTER, cx);
        let on_disk = (records(dir.path()), messages(dir.path()));
        assert_eq!(on_disk, if cloud { (0, 1) } else { (1, 0) });

        // Saved, not taken yet. The draft doesn't wait for a pause in typing.
        if !cloud {
            chat.answer(&request, json!({"commandId":"c"}), cx);
            assert_eq!(records(dir.path()), 0);
            continue;
        }
        let on_its_way = taken(&request["params"]);
        chat.answer(&request, on_its_way.clone(), cx);
        assert_eq!((records(dir.path()), messages(dir.path())), (0, 0));

        // The app crashed there and starts again: the message, no draft.
        launch(dir.path(), cx);
        let mut chat = open(true, cx);
        chat.rows = vec![on_its_way];
        chat.say(cx);
        let shown = chat.echoed(cx);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].1, "Ship it");
        assert_eq!(chat.draft(cx), "");

        // One that comes back as a draft is on disk again.
        chat.send("And this", false, cx);
        let request = chat.asked(methods::OUTBOX_SEND, cx);
        chat.refuse(&request, "cloud_plan_required", cx);
        assert_eq!(chat.draft(cx), "And this");
        chat.wait(SAVE_AFTER, cx);
        assert_eq!(records(dir.path()), 1);
    }
}

/// `Chat` with its drafts kept on disk.
fn open_cloud(cx: &mut TestAppContext) -> super::super::cloud::test_chat::Chat {
    let chat = super::super::cloud::test_chat::Chat::new(cx);
    chat.state
        .update(cx, |state, _| state.draft_home = Some(home("work")));
    chat.composer
        .update(cx, |composer, cx| composer.sync_draft_disk(cx));
    chat.settle(cx);
    chat
}

/// `Chat` as [`open_cloud`], with the engine the test plays as this
/// computer's: what an earlier run left is handed to it.
fn open_cloud_here(
    cx: &mut TestAppContext,
) -> (super::super::cloud::test_chat::Chat, Entity<AppState>) {
    let chat = super::super::cloud::test_chat::Chat::new(cx);
    let engine = chat.controller.engine();
    let here = cx.new(|_| {
        let mut state = AppState::new();
        state.set_test_engine(engine);
        state
    });
    cx.update(|cx| cx.set_global(crate::computers::ThisComputer(here.downgrade())));
    chat.state
        .update(cx, |state, _| state.draft_home = Some(home("work")));
    chat.composer
        .update(cx, |composer, cx| composer.sync_draft_disk(cx));
    chat.wait(ENGINE_LOOK, cx);
    (chat, here)
}

/// A message written before a crash goes out at the next start, as soon as
/// this computer's engine is there, though no window shows its chat.
#[gpui::test]
fn a_message_left_by_a_crash_goes_out_with_no_window_open(cx: &mut TestAppContext) {
    use serde_json::{Value, json};
    use zuse_protocol::methods;
    let dir = tempfile::tempdir().unwrap();
    launch(dir.path(), cx);
    let mut chat = open_cloud(cx);
    chat.send("Ship it", false, cx);
    let (_, sent) = chat.handed_over(cx);
    assert_eq!(messages(dir.path()), 1);

    // It crashes here. The next run has this computer's engine and no window.
    launch(dir.path(), cx);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (send, mut requests) = tokio::sync::mpsc::channel::<String>(64);
    let (replies, answers) = tokio::sync::mpsc::channel::<String>(64);
    let here = {
        let _entered = runtime.enter();
        let engine =
            crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(send, answers));
        cx.new(|_| {
            let mut state = AppState::new();
            state.set_test_engine(engine);
            state
        })
    };
    cx.update(|cx| cx.set_global(crate::computers::ThisComputer(here.downgrade())));
    let settle = |cx: &mut TestAppContext| {
        for _ in 0..8 {
            cx.run_until_parked();
            runtime.block_on(async { tokio::task::yield_now().await });
        }
        cx.run_until_parked();
    };
    let mut asked = |cx: &mut TestAppContext| -> Vec<Value> {
        settle(cx);
        std::iter::from_fn(|| requests.try_recv().ok())
            .map(|line| serde_json::from_str::<Value>(line.trim()).unwrap())
            .filter(|request| request["method"] == methods::OUTBOX_SEND)
            .collect()
    };
    cx.executor().advance_clock(ENGINE_LOOK);
    let handed = asked(cx);
    assert_eq!(handed.len(), 1, "{handed:?}");
    let params = &handed[0]["params"];
    assert_eq!(params["submit"]["messageId"], sent.submit.message_id);
    assert_eq!(params["submit"]["content"]["text"], "Ship it");
    let frame = json!({"id": handed[0]["id"], "ok": params});
    runtime
        .block_on(replies.send(format!("{frame}\n")))
        .unwrap();
    settle(cx);
    assert_eq!(messages(dir.path()), 0);
    // Once: nothing asks again.
    cx.executor().advance_clock(ENGINE_LOOK * 5);
    assert!(asked(cx).is_empty());
}

/// The app stops between the engine saving a message and the app hearing so.
/// The draft became the message in one write before the engine was asked, so
/// the next run has the message and no draft of it: it hands the same message
/// over again, files and all, and the engine knows it by its id.
#[gpui::test]
fn a_crash_between_handing_over_and_hearing_back_leaves_one_message_and_no_draft(
    cx: &mut TestAppContext,
) {
    use super::super::cloud::test_chat::taken;
    use zuse_protocol::methods;
    let dir = tempfile::tempdir().unwrap();
    launch(dir.path(), cx);
    let mut chat = open_cloud(cx);
    let picture = attachments::stage_png_bytes("pasted.png".into(), b"only here".to_vec());
    attach(&chat.composer, picture, cx);
    // Sent before the pause in typing that would have saved it.
    chat.send("Ship it", false, cx);
    let (_, sent) = chat.handed_over(cx);
    write(&chat.composer, "Next thing", cx);
    chat.wait(SAVE_AFTER, cx);
    assert_eq!((records(dir.path()), messages(dir.path())), (1, 1));

    // It crashes here: the engine has the message, the app never heard.
    launch(dir.path(), cx);
    let (mut chat, here) = open_cloud_here(cx);
    let (request, again) = chat.handed_over(cx);
    assert_eq!(again.submit.message_id, sent.submit.message_id);
    assert_eq!(again.submit.content.text, "Ship it");
    assert_eq!(again.conversation, sent.conversation);
    assert_eq!(again.files.len(), 1);
    assert_eq!(std::fs::read(&again.files[0].path).unwrap(), b"only here");
    assert_eq!(chat.draft(cx), "Next thing");
    assert!(staged(&chat.composer, cx).is_empty());
    chat.answer(&request, taken(&request["params"]), cx);
    assert_eq!((records(dir.path()), messages(dir.path())), (1, 0));

    // The run after that has nothing to hand over.
    drop(here);
    cx.run_until_parked();
    launch(dir.path(), cx);
    let (mut chat, _here) = open_cloud_here(cx);
    let asked = std::iter::from_fn(|| chat.next(cx)).collect::<Vec<_>>();
    assert!(
        asked
            .iter()
            .all(|request| request["method"] != methods::OUTBOX_SEND),
        "{asked:?}"
    );
    assert_eq!(chat.draft(cx), "Next thing");
}

/// The engine could not save the message: the folder is a draft again.
#[gpui::test]
fn a_message_the_engine_did_not_save_is_a_draft_again(cx: &mut TestAppContext) {
    use zuse_protocol::methods;
    let dir = tempfile::tempdir().unwrap();
    launch(dir.path(), cx);
    let mut chat = open_cloud(cx);
    chat.send("Ship it", false, cx);
    let request = chat.asked(methods::OUTBOX_SEND, cx);
    assert_eq!((records(dir.path()), messages(dir.path())), (0, 1));
    chat.error(&request, "disk full", cx);
    chat.wait(SAVE_AFTER, cx);
    assert_eq!(chat.draft(cx), "Ship it");
    assert_eq!((records(dir.path()), messages(dir.path())), (1, 0));
}

/// The engine keeps a refused message until its text is on disk as a draft,
/// so a crash at any point leaves it in one of the two.
#[gpui::test]
fn a_refused_message_is_let_go_only_once_its_draft_is_saved(cx: &mut TestAppContext) {
    use super::super::cloud::test_chat::{refused, taken};
    use zuse_protocol::methods;
    let dir = tempfile::tempdir().unwrap();
    launch(dir.path(), cx);
    let mut chat = open_cloud(cx);
    chat.send("Ship it", false, cx);
    let request = chat.asked(methods::OUTBOX_SEND, cx);
    chat.answer(&request, taken(&request["params"]), cx);
    let mut refused = refused(&request["params"], "cloud_plan_required");
    chat.rows = vec![refused.clone()];
    chat.say(cx);
    let ack = chat.asked(methods::OUTBOX_ACK, cx);
    assert_eq!(
        ack["params"]["messageId"],
        request["params"]["submit"]["messageId"]
    );
    let saved = draft_folders(&dir.path().join(DIRECTORY));
    let record = std::fs::read_to_string(saved[0].join(FILE)).unwrap();
    assert!(record.contains("Ship it"));

    // It crashed before the engine heard: one copy, not two.
    launch(dir.path(), cx);
    let mut chat = open_cloud(cx);
    // (Another run of the app: this one's claim on the message is over.)
    refused["submit"]["messageId"] = "another-run".into();
    chat.rows = vec![refused];
    chat.say(cx);
    chat.wait(Duration::from_secs(2), cx);
    assert_eq!(chat.draft(cx), "Ship it");
    let ack = chat.asked(methods::OUTBOX_ACK, cx);
    assert_eq!(ack["params"]["messageId"], "another-run");
}

/// Close `chat` and open it again, for the same account and computer.
fn reopen(
    chat: &mut super::super::cloud::test_chat::Chat,
    cx: &mut TestAppContext,
) -> serde_json::Value {
    let home = chat
        .composer
        .read_with(cx, |composer, _| composer.kept.home.clone());
    chat.state.update(cx, |state, _| state.draft_home = home);
    chat.reopen(cx)
}

/// Switching the workspace closes the chat. What was on its way is there
/// when it opens again, wherever it was: exactly one of a message or a draft.
#[gpui::test]
fn a_chat_closed_in_the_middle_of_a_send_loses_nothing(cx: &mut TestAppContext) {
    use super::super::cloud::test_chat::{refused, taken};
    use zuse_protocol::methods;
    // Closed before the engine answered: it is saved all the same, and is
    // the chat's message, not its draft.
    let dir = tempfile::tempdir().unwrap();
    launch(dir.path(), cx);
    let mut chat = open_cloud(cx);
    let picture = attachments::stage_png_bytes("pasted.png".into(), b"only here".to_vec());
    attach(&chat.composer, picture, cx);
    chat.send("Ship it", false, cx);
    let request = chat.asked(methods::OUTBOX_SEND, cx);
    assert_eq!(messages(dir.path()), 1, "on disk until the engine has it");
    reopen(&mut chat, cx);
    chat.saved(&request, cx);
    assert_eq!(chat.draft(cx), "");
    assert!(staged(&chat.composer, cx).is_empty());
    assert_eq!(chat.echoed(cx).len(), 1);
    assert_eq!(records(dir.path()), 0);

    // Handed over: it is the engine's, and refused while nobody looked.
    let dir = tempfile::tempdir().unwrap();
    launch(dir.path(), cx);
    let mut chat = open_cloud(cx);
    chat.send("Ship that", false, cx);
    let request = chat.asked(methods::OUTBOX_SEND, cx);
    chat.answer(&request, taken(&request["params"]), cx);
    reopen(&mut chat, cx);
    assert_eq!(chat.draft(cx), "");
    chat.rows = vec![refused(&request["params"], "cloud_plan_required")];
    chat.say(cx);
    chat.wait(Duration::from_secs(2), cx);
    assert_eq!(chat.draft(cx), "Ship that");
    assert_eq!(records(dir.path()), 1);
    chat.asked(methods::OUTBOX_ACK, cx);
}

/// 0.29.4 kept a cloud chat's whole settings with its draft. Its text and
/// files still come back.
#[gpui::test]
fn a_draft_saved_by_the_previous_release_comes_back(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    launch(dir.path(), cx);
    let composer = open("work", Some("chat"), cx);
    write(&composer, "From before", cx);
    rest(cx);
    drop(composer);
    cx.run_until_parked();
    let saved = draft_folders(&dir.path().join(DIRECTORY))[0].join(FILE);
    let mut record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&saved).unwrap()).unwrap();
    record["settings"] = serde_json::json!({"cloud": {"harness":"codex","model":"m",
        "reasoning":null,"modelOptions":{},"sandbox":"workspace-write","plan":false}});
    std::fs::write(&saved, record.to_string()).unwrap();

    launch(dir.path(), cx);
    let composer = open("work", Some("chat"), cx);
    assert_eq!(text(&composer, cx), "From before");
}

#[gpui::test]
fn an_emptied_draft_leaves_the_disk(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    launch(dir.path(), cx);
    let composer = open("work", None, cx);
    write(&composer, "Never mind", cx);
    attach(
        &composer,
        attachments::stage_png_bytes("pasted.png".into(), b"pixels".to_vec()),
        cx,
    );
    rest(cx);
    assert_eq!(records(dir.path()), 1);
    let id = staged(&composer, cx)[0].id.clone();
    composer.update(cx, |composer, cx| composer.remove_attachment(&id, cx));
    write(&composer, "", cx);
    rest(cx);
    assert_eq!(records(dir.path()), 0);
}

#[gpui::test]
fn picks_made_for_a_new_chat_come_back_with_its_draft(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    launch(dir.path(), cx);
    let picks: DraftSettings = serde_json::from_value(serde_json::json!({
        "sandbox": "read-only", "plan": true, "newWorktree": true,
    }))
    .unwrap();
    let pickers = |composer: &Entity<Composer>, cx: &mut TestAppContext| {
        composer.read_with(cx, |composer, _| composer.pickers.clone())
    };
    let composer = open("work", None, cx);
    write(&composer, "Try another way", cx);
    pickers(&composer, cx).update(cx, |pickers, cx| {
        pickers.restore_draft_settings(picks.clone(), cx)
    });
    cx.run_until_parked();
    // Another chat in between shows its own settings.
    select(&composer, Some("chat"), cx);
    select(&composer, None, cx);
    let shown = pickers(&composer, cx).read_with(cx, |pickers, cx| pickers.draft_settings(cx));
    assert_eq!(shown, Some(Some(picks.clone())));
    drop(composer);
    cx.run_until_parked();

    launch(dir.path(), cx);
    let composer = open("work", None, cx);
    let shown = pickers(&composer, cx).read_with(cx, |pickers, cx| pickers.draft_settings(cx));
    assert_eq!(shown, Some(Some(picks)));
}

#[gpui::test]
fn a_workspace_that_comes_back_under_a_new_engine_keeps_its_draft(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    launch(dir.path(), cx);
    let composer = open("work", None, cx);
    write(&composer, "Half a thought", cx);
    let switch = |scope: &str, workspace: &str, cx: &mut TestAppContext| {
        composer.update(cx, |composer, cx| {
            composer.state.update(cx, |state, _| {
                state.draft_home = Some(home(workspace));
            });
            composer.switch_profile_scope(scope.into(), cx);
            composer.sync_draft_disk(cx);
        });
        cx.run_until_parked();
    };
    composer.update(cx, |composer, cx| {
        composer.switch_profile_scope("engine-1".into(), cx)
    });
    switch("other", "elsewhere", cx);
    assert_eq!(text(&composer, cx), "");
    switch("engine-2", "work", cx);
    assert_eq!(text(&composer, cx), "Half a thought");
    drop(composer);
    cx.run_until_parked();

    launch(dir.path(), cx);
    let composer = open("work", None, cx);
    assert_eq!(text(&composer, cx), "Half a thought");
    assert_eq!(records(dir.path()), 1);
}

#[gpui::test]
fn an_account_that_signs_out_takes_its_drafts_along(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    launch(dir.path(), cx);
    let composer = open("work", Some("chat"), cx);
    write(&composer, "Private", cx);
    rest(cx);
    assert_eq!(records(dir.path()), 1);
    write(&composer, "Private, and typed just before", cx);
    cx.update(|cx| {
        account_is(Some("ana"), cx);
        account_is(None, cx);
    });
    composer.update(cx, |composer, cx| {
        composer.state.update(cx, |state, _| {
            state.draft_home = Some(Home {
                account: String::new(),
                workspace: "local".into(),
                computer: String::new(),
            })
        });
        composer.sync_draft_disk(cx);
    });
    rest(cx);
    assert_eq!(records(dir.path()), 0);
    drop(composer);
    cx.run_until_parked();
    assert_eq!(records(dir.path()), 0);
}

#[test]
fn old_drafts_leave_the_disk_and_recent_ones_stay() {
    let dir = tempfile::tempdir().unwrap();
    let draft = |name: &str| {
        let folder = dir.path().join("workspace").join(name);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(FILE), b"{}").unwrap();
        folder
    };
    let (old, recent) = (draft("old"), draft("recent"));
    let now = std::time::SystemTime::now();
    std::fs::File::options()
        .write(true)
        .open(old.join(FILE))
        .unwrap()
        .set_modified(now - MAX_AGE - Duration::from_secs(1))
        .unwrap();
    sweep(dir.path(), &Shared::default(), now);
    assert!(!old.exists() && recent.exists());
}

fn message(id: &str) -> outbox::Send {
    serde_json::from_value(serde_json::json!({
        "conversation": {"accountId": "ana", "workspaceId": "task", "sessionId": "session"},
        "submit": {"messageId": id, "content": {"text": "Ship it"}, "intent": "run"},
        "files": [],
    }))
    .unwrap()
}

/// The draft in `folder` becomes a message, as `change` number `sequence`.
fn become_message(folder: &Path, sequence: u64, shared: &Shared) -> std::io::Result<()> {
    let mut send = message("m1");
    let change = Change {
        folder: folder.to_owned(),
        sequence,
        what: What::Message {
            from: send_from(folder, &mut send),
            send: Box::new(send),
        },
    };
    change.run(shared)
}

/// A send whose folder an earlier change was still to remove was refused, and
/// a removal a moment later took the message with it.
#[gpui::test]
fn a_removal_from_before_a_send_never_takes_the_message(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    launch(dir.path(), cx);
    let mut chat = open_cloud(cx);
    let folder = chat.composer.read_with(cx, |composer, cx| {
        let home = composer.kept.home.clone().unwrap();
        cx.global::<DraftDisk>().chat_folder(&home, "session")
    });
    write(&chat.composer, "Ship it", cx);
    chat.wait(SAVE_AFTER, cx);
    assert_eq!(records(dir.path()), 1);
    // Asked for after that save, by another window showing the chat, say.
    let (before, after, shared) = cx.update(|cx| {
        let disk = cx.global_mut::<DraftDisk>();
        let before = disk.change(folder.clone(), What::Remove);
        let after = disk.change(folder.clone(), What::Remove);
        (before, after, disk.shared.clone())
    });
    chat.send("Ship it", false, cx);
    before.run(&shared).unwrap();
    chat.handed_over(cx);
    assert_eq!(messages(dir.path()), 1);
    // The engine has not said it has the message: this is the only copy.
    after.run(&shared).unwrap();
    assert_eq!(messages(dir.path()), 1);
}

/// Nothing else changes the folder while the draft becomes a message.
#[test]
fn a_draft_becomes_a_message_in_turn_with_the_other_changes() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("a").join("w").join("chat");
    let shared = Arc::new(Shared::default());
    let changing = lock(&shared.done);
    let writing = std::thread::spawn({
        let (folder, shared) = (folder.clone(), shared.clone());
        move || become_message(&folder, 2, &shared)
    });
    std::thread::sleep(Duration::from_millis(200));
    assert!(!folder.exists(), "written while another change was made");
    drop(changing);
    writing.join().unwrap().unwrap();
    assert!(folder.join(SENDING).exists());
}

/// The draft of a message the engine did not take is on disk, though it was
/// saved only after it became the message.
#[test]
fn a_draft_saved_late_is_there_when_its_message_was_not_taken() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("a").join("w").join("chat");
    let shared = Shared::default();
    let late = Change {
        folder: folder.clone(),
        sequence: 1,
        what: What::Write {
            home: home("work"),
            chat: "chat".into(),
            text: "Ship it".into(),
            files: Vec::new(),
            captures: Vec::new(),
            settings: None,
            joined: Vec::new(),
        },
    };
    become_message(&folder, 2, &shared).unwrap();
    late.run(&shared).unwrap();
    assert!(folder.join(SENDING).exists());
    assert!(folder.join(FILE).exists());
}

/// A message an earlier run left has yet to be handed over: the chat's next
/// message is not written over it.
#[gpui::test]
fn the_next_message_never_replaces_one_left_by_an_earlier_run(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    launch(dir.path(), cx);
    let mut chat = open_cloud(cx);
    chat.send("Ship it", false, cx);
    chat.handed_over(cx);
    assert_eq!(messages(dir.path()), 1);

    launch(dir.path(), cx);
    let mut chat = open_cloud(cx);
    chat.send("And this", false, cx);
    chat.handed_over(cx);
    assert_eq!(messages(dir.path()), 2);
}

/// Only a full disk asks for disk space. What went wrong stays with the
/// notice, for its copy button.
#[gpui::test]
fn a_send_that_could_not_be_written_says_so_without_blaming_the_disk(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    launch(dir.path(), cx);
    let chat = open_cloud(cx);
    // Where the drafts go is a file.
    let drafts = dir.path().join(DIRECTORY);
    let _ = std::fs::remove_dir_all(&drafts);
    std::fs::write(&drafts, b"").unwrap();
    chat.send("Ship it", false, cx);
    chat.wait(SAVE_AFTER, cx);
    assert_eq!(chat.draft(cx), "Ship it");
    let failure = chat
        .composer
        .read_with(cx, |composer, _| composer.failure.clone())
        .unwrap();
    let shown = super::super::tray::send_failure_detail(&failure);
    assert_eq!(
        shown,
        "Send failed: This message couldn't be saved on this device. Send it again."
    );
    assert!(failure.contains("os error"), "{failure}");
}

/// `Chat` on this computer's own engine, its drafts kept on disk, with a
/// second chat "other".
fn open_here(cx: &mut TestAppContext) -> super::super::cloud::test_chat::Chat {
    let chat = super::super::cloud::test_chat::Chat::local(cx);
    chat.state.update(cx, |state, _| {
        state.draft_home = Some(home("work"));
        let mut other = state.chats[0].clone();
        other.id = "other".into();
        state.chats.push(other);
    });
    chat.composer
        .update(cx, |composer, cx| composer.sync_draft_disk(cx));
    chat.settle(cx);
    chat
}
/// Send `text` with a file, and return the first upload of it.
fn send_with_a_file(
    chat: &mut super::super::cloud::test_chat::Chat,
    text: &str,
    cx: &mut TestAppContext,
) -> serde_json::Value {
    let file = StagedAttachment::from_file("notes.txt", b"hello".to_vec());
    attach(&chat.composer, file, cx);
    write(&chat.composer, text, cx);
    chat.wait(SAVE_AFTER, cx);
    chat.send(text, false, cx);
    chat.asked(zuse_protocol::methods::UPLOAD_CHUNK, cx)
}
/// The file of `upload` is there.
fn uploaded(
    chat: &mut super::super::cloud::test_chat::Chat,
    upload: &serde_json::Value,
    cx: &mut TestAppContext,
) {
    chat.answer(upload, serde_json::json!({}), cx);
    let commit = chat.asked(zuse_protocol::methods::UPLOAD_COMMIT, cx);
    let path = serde_json::json!({"path":"/uploads/notes.txt"});
    chat.answer(&commit, path, cx);
}
/// The messages the engine is asked to take, until nothing more is asked:
/// the chat of each and what it says. Each is taken.
fn taken_here(
    chat: &mut super::super::cloud::test_chat::Chat,
    cx: &mut TestAppContext,
) -> Vec<(String, String)> {
    use zuse_protocol::methods;
    let mut taken = Vec::new();
    while let Some(request) = chat.next(cx) {
        let params = &request["params"];
        let said = match request["method"].as_str().unwrap() {
            methods::QUEUE_MESSAGE => &params["text"],
            methods::QUEUE_COMMAND => &params["command"]["request"]["prompt"],
            _ => continue,
        };
        let said = said.as_str().unwrap().lines().next().unwrap().to_owned();
        taken.push((params["chatId"].as_str().unwrap().to_owned(), said));
        chat.answer(&request, serde_json::json!({"id":"q","commandId":"c"}), cx);
    }
    taken
}

/// On this computer's own engine: a message whose file is still going up is
/// not lost to the next one sent, in another chat, which doesn't wait for it.
/// Its draft is on disk until the engine has it.
#[gpui::test]
fn a_send_in_another_chat_cancels_none_still_uploading(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    launch(dir.path(), cx);
    let mut chat = open_here(cx);
    let upload = send_with_a_file(&mut chat, "One", cx);
    select(&chat.composer, Some("other"), cx);
    chat.send("Two", false, cx);
    assert_eq!(
        taken_here(&mut chat, cx),
        [("other".to_owned(), "Two".to_owned())]
    );
    chat.wait(SAVE_AFTER, cx);
    assert_eq!(records(dir.path()), 1, "the engine doesn't have it yet");
    uploaded(&mut chat, &upload, cx);
    assert_eq!(
        taken_here(&mut chat, cx),
        [("session".to_owned(), "One".to_owned())]
    );
    chat.wait(SAVE_AFTER, cx);
    assert_eq!(records(dir.path()), 0);
}

/// The same for the first message of a new chat, while the chat is made.
#[gpui::test]
fn a_send_in_another_chat_cancels_no_new_chats_first_message(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    launch(dir.path(), cx);
    let mut chat = open_here(cx);
    select(&chat.composer, None, cx);
    chat.send("One", false, cx);
    let create = std::iter::from_fn(|| chat.next(cx))
        .find(|request| request["params"]["op"] == "createChat")
        .expect("the chat is made");
    let made = create["params"]["chatId"].as_str().unwrap().to_owned();
    select(&chat.composer, Some("other"), cx);
    chat.send("Two", false, cx);
    assert_eq!(
        taken_here(&mut chat, cx),
        [("other".to_owned(), "Two".to_owned())]
    );
    chat.answer(&create, serde_json::json!({}), cx);
    assert_eq!(taken_here(&mut chat, cx), [(made, "One".to_owned())]);
}

/// A chat on an engine has the same line: a message waits for the one whose
/// file is going up, also once the chat is closed.
#[gpui::test]
fn a_chat_on_an_engine_keeps_its_line(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    launch(dir.path(), cx);
    let mut chat = open_here(cx);
    let upload = send_with_a_file(&mut chat, "One", cx);
    chat.send("Two", true, cx);
    assert_eq!(taken_here(&mut chat, cx), [], "Two waits for One");
    // Closed: another composer is in front now.
    chat.composer = cx.new(|cx| Composer::new(cx.new(|_| AppState::new()), cx));
    chat.settle(cx);
    uploaded(&mut chat, &upload, cx);
    assert_eq!(
        taken_here(&mut chat, cx),
        ["One", "Two"].map(|text| ("session".to_owned(), text.to_owned()))
    );
}

/// The first message of a new chat can't be handed over: the chat is not
/// made, and it is back on the canvas with its file and why. So is one sent
/// behind it, which has no chat to go to.
#[gpui::test]
fn a_new_chat_that_fails_gives_back_every_message(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    launch(dir.path(), cx);
    let mut chat = open_here(cx);
    select(&chat.composer, None, cx);
    let upload = send_with_a_file(&mut chat, "One", cx);
    chat.send("Two", true, cx);
    chat.error(&upload, "disk full", cx);
    let mut quiet = 0;
    while quiet < 60 {
        let Some(request) = chat.next(cx) else {
            quiet += 1;
            chat.wait(Duration::from_secs(1), cx);
            continue;
        };
        quiet = 0;
        let method = request["method"].as_str().unwrap();
        assert!(!method.starts_with("queue"), "{method}: nothing is sent");
        if method == zuse_protocol::methods::UPLOAD_CHUNK {
            chat.error(&request, "disk full", cx);
        } else if request["params"]["op"] == "deleteChat" {
            chat.answer(&request, serde_json::json!({}), cx);
        }
    }
    let selected = chat
        .state
        .read_with(cx, |state, _| state.selected_chat.clone());
    assert_eq!(selected, None, "back on the canvas");
    let draft = chat.draft(cx);
    let lines: Vec<_> = draft.lines().filter(|line| !line.is_empty()).collect();
    assert_eq!(lines, ["One", "Two"]);
    assert_eq!(staged(&chat.composer, cx).len(), 1, "with its file");
    assert!(chat.failure(cx).is_some(), "and why");
}
