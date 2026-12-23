use super::*;
use crate::attachments;
use gpui::{AppContext as _, TestAppContext};

/// One run of the app over the data folder `root`.
fn launch(root: &Path, cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_base::init(cx);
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

fn records(root: &Path) -> usize {
    draft_folders(&root.join(DIRECTORY))
        .iter()
        .filter(|draft| draft.join(FILE).exists())
        .count()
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
    use super::super::cloud::test_chat::{Chat, answered};
    use serde_json::json;
    use zuse_protocol::{methods, submit::OutgoingState};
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
            methods::SUBMIT_MESSAGE
        } else {
            methods::QUEUE_COMMAND
        };
        let request = chat.asked(method, cx);
        // A crash now has only the draft.
        chat.wait(SAVE_AFTER, cx);
        assert_eq!(records(dir.path()), 1, "cloud: {cloud}");

        // Saved, not taken yet. The draft doesn't wait for a pause in typing.
        if !cloud {
            chat.answer(&request, json!({"commandId":"c"}), cx);
            assert_eq!(records(dir.path()), 0);
            continue;
        }
        let on_its_way = answered(&request["params"], OutgoingState::Sending);
        chat.answer(&request, on_its_way.clone(), cx);
        assert_eq!(records(dir.path()), 0);

        // The app crashed there and starts again: the message, no draft.
        launch(dir.path(), cx);
        let mut chat = open(true, cx);
        let earlier = chat.earlier.clone();
        chat.stream(&earlier, json!([on_its_way]), cx);
        let shown = chat.echoed(cx);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].1, "Ship it");
        assert_eq!(chat.draft(cx), "");

        // One that comes back as a draft is on disk again.
        chat.send("And this", false, cx);
        let request = chat.asked(methods::SUBMIT_MESSAGE, cx);
        chat.refuse(&request, "No room.", cx);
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

/// A message whose files still upload is only on this device. The next draft
/// must not take its place on disk.
#[gpui::test]
fn a_new_draft_leaves_the_message_still_uploading_on_disk(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    launch(dir.path(), cx);
    let chat = open_cloud(cx);
    let picture = attachments::stage_png_bytes("pasted.png".into(), b"only here".to_vec());
    attach(&chat.composer, picture, cx);
    // Sent before the pause in typing that would have saved it.
    chat.send("Ship it", false, cx);
    chat.settle(cx);
    assert_eq!(records(dir.path()), 1);
    write(&chat.composer, "Next thing", cx);
    chat.wait(SAVE_AFTER, cx);

    // It crashes here.
    launch(dir.path(), cx);
    let chat = open_cloud(cx);
    let draft = chat.draft(cx);
    assert!(draft.contains("Ship it"), "{draft}");
    assert!(draft.contains("Next thing"), "{draft}");
    assert_eq!(staged(&chat.composer, cx)[0].bytes(), b"only here");
    // Joined, they are one draft, and stay one.
    chat.wait(SAVE_AFTER, cx);
    assert_eq!(records(dir.path()), 1);
    launch(dir.path(), cx);
    let chat = open_cloud(cx);
    assert_eq!(chat.draft(cx), draft);
    assert_eq!(staged(&chat.composer, cx).len(), 1);
}

/// The engine keeps a refused message until its text is on disk as a draft,
/// so a crash at any point leaves it in one of the two.
#[gpui::test]
fn a_refused_message_is_dropped_only_once_its_draft_is_saved(cx: &mut TestAppContext) {
    use super::super::cloud::test_chat::answered;
    use zuse_protocol::{methods, submit::OutgoingState};
    let dir = tempfile::tempdir().unwrap();
    launch(dir.path(), cx);
    let mut chat = open_cloud(cx);
    chat.send("Ship it", false, cx);
    let request = chat.asked(methods::SUBMIT_MESSAGE, cx);
    let refused = OutgoingState::Refused {
        reason: "No room.".into(),
    };
    let refused = answered(&request["params"], refused);
    chat.answer(&request, refused.clone(), cx);
    let act = chat.asked(methods::ACT_ON_MESSAGE, cx);
    assert_eq!(act["params"]["verb"], "dismiss");
    let saved = draft_folders(&dir.path().join(DIRECTORY));
    let record = std::fs::read_to_string(saved[0].join(FILE)).unwrap();
    assert!(record.contains("Ship it"));

    // It crashed before the engine forgot the message: one copy, not two.
    launch(dir.path(), cx);
    let mut chat = open_cloud(cx);
    let earlier = chat.earlier.clone();
    let mut refused = refused;
    // (Another run of the app: this one's claim on the message is over.)
    refused["submission"]["id"] = "another-run".into();
    chat.stream(&earlier, serde_json::json!([refused]), cx);
    chat.wait(Duration::from_secs(2), cx);
    assert_eq!(chat.draft(cx), "Ship it");
    let act = chat.asked(methods::ACT_ON_MESSAGE, cx);
    assert_eq!(act["params"]["verb"], "dismiss");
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
/// when it opens again, wherever it was.
#[gpui::test]
fn a_chat_closed_in_the_middle_of_a_send_loses_nothing(cx: &mut TestAppContext) {
    use super::super::cloud::test_chat::answered;
    use serde_json::json;
    use zuse_protocol::{methods, submit::OutgoingState};
    // Its files still upload: it was never sent, so it is the draft again.
    let dir = tempfile::tempdir().unwrap();
    launch(dir.path(), cx);
    let mut chat = open_cloud(cx);
    let picture = attachments::stage_png_bytes("pasted.png".into(), b"only here".to_vec());
    attach(&chat.composer, picture, cx);
    chat.send("Ship it", false, cx);
    chat.settle(cx);
    let left = reopen(&mut chat, cx);
    chat.stream(&left, json!([]), cx);
    assert_eq!(chat.draft(cx), "Ship it");
    assert_eq!(staged(&chat.composer, cx)[0].bytes(), b"only here");

    // Handed over: it is the engine's, and refused while nobody looked.
    let dir = tempfile::tempdir().unwrap();
    launch(dir.path(), cx);
    let mut chat = open_cloud(cx);
    chat.send("Ship that", false, cx);
    let request = chat.asked(methods::SUBMIT_MESSAGE, cx);
    let sending = answered(&request["params"], OutgoingState::Sending);
    chat.answer(&request, sending.clone(), cx);
    let old = chat.asked(methods::WATCH_MESSAGES, cx);
    let left = reopen(&mut chat, cx);
    let refused = OutgoingState::Refused {
        reason: "No room.".into(),
    };
    let refused = answered(&request["params"], refused);
    chat.stream(&old, json!([refused.clone()]), cx);
    assert_eq!(chat.draft(cx), "");
    chat.stream(&left, json!([refused]), cx);
    chat.wait(Duration::from_secs(2), cx);
    assert_eq!(chat.draft(cx), "Ship that");
    assert_eq!(records(dir.path()), 1);
    let act = chat.asked(methods::ACT_ON_MESSAGE, cx);
    assert_eq!(act["params"]["verb"], "dismiss");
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
