use gpui::{TestAppContext, WindowHandle};
use serde_json::json;

use super::*;

/// A window on this computer with two projects, `docs` in front.
fn window(cx: &mut TestAppContext, dir: &tempfile::TempDir) -> WindowHandle<Shell> {
    cx.update(|cx| {
        gpui_base::init(cx);
        cx.set_global(Theme::default());
        crate::app_menus::init(cx);
        crate::history::init(
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
            cx,
        );
    });
    let data_dir = dir.path().to_path_buf();
    let window = cx.add_window(|_, cx| {
        let state = cx.new(|_| {
            let space = |id: &str| {
                serde_json::from_value(json!({
                    "id": id, "deviceId": "local", "path": format!("/code/{id}"),
                    "remoteRepository": format!("git@github.com:acme/{id}.git"),
                    "gitDetected": true, "createdAt": "2026-12-01T00:00:00Z"
                }))
                .unwrap()
            };
            let mut state = AppState::new();
            state.connection = zuse_protocol::view::ConnectionStatus::Ready;
            state.workspace_scope = Some(WorkspaceScope::Local);
            state.local_device_id = Some("local".into());
            state.spaces = vec![space("docs"), space("web")];
            state.selected_space = Some("docs".into());
            state.auto_selected = true;
            state.spaces_synced = true;
            state.chats_synced = true;
            state
        });
        Shell::new(
            state,
            EngineBootConfig {
                target: None,
                data_dir,
                ipc_port: 0,
                edge_url: "http://127.0.0.1:1".into(),
                edge_token: None,
                org_id: None,
                workos_client_id: None,
                default_harness: zuse_protocol::HarnessId::Mock,
            },
            cx,
        )
    });
    cx.run_until_parked();
    window
}

fn open(window: &WindowHandle<Shell>, link: &str, cx: &mut TestAppContext) {
    window
        .update(cx, |shell, _, cx| {
            shell
                .state
                .update(cx, |state, cx| state.open_deep_link(link, cx))
        })
        .unwrap();
    cx.run_until_parked();
}

fn place(window: &WindowHandle<Shell>, placing: Placing, cx: &mut TestAppContext) {
    window
        .update(cx, |shell, _, cx| shell.place_reviewed_prompt(placing, cx))
        .unwrap();
    cx.run_until_parked();
}

#[derive(Debug, PartialEq)]
struct Seen {
    draft: String,
    project: Option<String>,
    missing: Option<String>,
    /// The dialog is up; `true` when it asks about a draft.
    asks: Option<bool>,
}

fn seen(window: &WindowHandle<Shell>, cx: &mut TestAppContext) -> Seen {
    window
        .update(cx, |shell, _, cx| {
            let state = shell.state.read(cx);
            assert!(state.chats.is_empty(), "a link never sends");
            Seen {
                draft: shell
                    .chat(cx)
                    .composer()
                    .read(cx)
                    .linkable_draft(cx)
                    .map(|(text, _)| text)
                    .unwrap_or_default(),
                project: state.selected_space.clone(),
                missing: state
                    .missing_repository
                    .as_ref()
                    .map(|repository| repository.clone_url.clone()),
                asks: shell.prompt_review.as_ref().map(|review| review.draft),
            }
        })
        .unwrap()
}

fn draft(text: &str, project: &str) -> Seen {
    Seen {
        draft: text.into(),
        project: Some(project.into()),
        missing: None,
        asks: None,
    }
}

#[gpui::test]
fn a_link_opens_as_a_draft_in_its_project(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = window(cx, &dir);
    open(
        &window,
        "zuse://new?prompt=Fix%20the%20build&repo=Acme/Web",
        cx,
    );
    assert_eq!(seen(&window, cx), draft("Fix the build", "web"));
}

#[gpui::test]
fn a_draft_is_only_changed_when_asked(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = window(cx, &dir);
    open(&window, "zuse://new?prompt=First", cx);
    assert_eq!(seen(&window, cx), draft("First", "docs"));

    let second = "zuse://new?prompt=Second&repo=acme/web";
    open(&window, second, cx);
    let asks = Seen {
        asks: Some(true),
        ..draft("First", "docs")
    };
    assert_eq!(seen(&window, cx), asks);
    window
        .update(cx, |shell, _, cx| shell.close_prompt_review(cx))
        .unwrap();
    assert_eq!(seen(&window, cx), draft("First", "docs"), "Cancel");

    open(&window, second, cx);
    place(&window, Placing::After, cx);
    assert_eq!(seen(&window, cx), draft("First\nSecond", "web"));

    open(&window, "zuse://new?prompt=Third", cx);
    place(&window, Placing::Instead, cx);
    assert_eq!(seen(&window, cx).draft, "Third");
}

#[gpui::test]
fn a_repository_that_is_not_here_can_be_cloned(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = window(cx, &dir);
    open(&window, "zuse://new?prompt=Hi&repo=acme/other", cx);
    assert_eq!(
        seen(&window, cx),
        Seen {
            draft: "Hi".into(),
            project: None,
            missing: Some("https://github.com/acme/other.git".into()),
            asks: None,
        }
    );
}

#[gpui::test]
fn a_prompt_that_hides_something_is_shown_first(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = window(cx, &dir);
    open(&window, "zuse://new?prompt=Hi%E2%80%8B", cx);
    let asks = Seen {
        asks: Some(false),
        ..draft("", "docs")
    };
    assert_eq!(seen(&window, cx), asks);
    place(&window, Placing::IntoEmpty, cx);
    assert_eq!(seen(&window, cx), draft("Hi", "docs"));
}

#[gpui::test]
fn a_link_waits_for_the_projects(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = window(cx, &dir);
    let synced = |synced, cx: &mut TestAppContext| {
        window
            .update(cx, |shell, _, cx| {
                shell.state.update(cx, |state, cx| {
                    state.spaces_synced = synced;
                    cx.notify();
                })
            })
            .unwrap();
        cx.run_until_parked();
    };
    synced(false, cx);
    open(&window, "zuse://new?prompt=Hi&repo=acme/web", cx);
    assert_eq!(seen(&window, cx), draft("", "docs"));
    synced(true, cx);
    assert_eq!(seen(&window, cx), draft("Hi", "web"));
}

#[test]
fn a_links_agent_and_model_read_as_the_message_box_shows_them() {
    let look = |agent: Option<&str>, model: Option<&str>| {
        let mut link = PromptLink::new("Hi").unwrap();
        link.agent = agent.map(str::to_owned);
        link.model = model.map(str::to_owned);
        linked_run_look(&link).map(|(mark, _, name)| (mark, name))
    };
    use crate::icons::{BOT, CLAUDE_MARK, CODEX_MARK};
    let named = |mark, name: &str| Some((mark, name.to_owned()));
    assert_eq!(look(None, None), None);
    assert_eq!(look(Some("codex"), None), named(CODEX_MARK, "Codex"));
    assert_eq!(
        look(Some("claude-code"), Some("claude-opus-5-6")),
        named(CLAUDE_MARK, "Opus 5.6")
    );
    assert_eq!(look(None, Some("some-model")), named(BOT, "some-model"));
    assert_eq!(look(Some("not one"), None), named(BOT, "not one"));
}
