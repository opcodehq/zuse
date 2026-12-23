use super::*;
use gpui::{AppContext as _, Entity, TestAppContext};

fn signed_in(user: &str) -> Value {
    json!({"user":{"id":user},"login":null,"error":null,"orgId":"team"})
}

fn app(root: &Path, cx: &mut TestAppContext) -> Entity<AppState> {
    let state = cx.new(|_| {
        let mut state = AppState::new();
        state.data_dir = Some(root.to_path_buf());
        state
    });
    cx.update(|cx| crate::computers::claim_this_computer(&state, cx));
    state
}

fn report(state: &Entity<AppState>, status: Value, cx: &mut TestAppContext) {
    state.update(cx, |state, cx| {
        state.apply_cloud_account(status);
        state.account_reported(cx);
    });
    cx.run_until_parked();
}

fn chats(state: &Entity<AppState>, cx: &mut TestAppContext) -> Vec<String> {
    state.read_with(cx, |state, _| {
        state.chats.iter().map(|chat| chat.id.clone()).collect()
    })
}

fn files(root: &Path) -> usize {
    std::fs::read_dir(root.join(DIRECTORY))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|account| std::fs::read_dir(account.path()).ok())
        .map(Iterator::count)
        .sum()
}

/// A restart opens the workspace as it was last seen, before any engine is
/// there, and signing out leaves nothing of it on this computer.
#[gpui::test]
fn a_workspace_reopens_from_disk_until_its_account_signs_out(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    cx.update(super::super::cloud_account::init);
    let first = app(root.path(), cx);
    report(&first, signed_in("alice"), cx);
    first.update(cx, |state, cx| {
        state.chats = vec![
            serde_json::from_value(json!({"id":"chat","title":"chat","deviceId":"local",
            "archived":false,"createdAt":"2026-09-20T00:00:00Z"}))
            .unwrap(),
        ];
        // Lists still arriving are not how the workspace looks.
        state.save_workspace(cx);
        assert!(state.foreground.known.is_empty());
        state.chats_synced = true;
        state.spaces_synced = true;
        state.save_workspace(cx);
    });
    cx.run_until_parked();
    drop(first);

    let restarted = app(root.path(), cx);
    report(&restarted, signed_in("alice"), cx);
    assert_eq!(chats(&restarted, cx), ["chat"]);

    // A status that names nobody yet is not a sign-out.
    report(&restarted, json!({"login":null,"error":null}), cx);
    assert_eq!(files(root.path()), 1);

    report(
        &restarted,
        json!({"user":null,"login":null,"error":null,"orgId":null}),
        cx,
    );
    assert_eq!(files(root.path()), 0);

    let other = app(root.path(), cx);
    report(&other, signed_in("bob"), cx);
    assert!(chats(&other, cx).is_empty());
}
