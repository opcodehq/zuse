//! The Zappers sidebar section's thread rows (ZAP-15): one status dot in a
//! fixed column, the Projects rows' geometry, an archive button only on
//! hover that the label always ends before, and no duplicate spinner on the
//! Zapper row.
use super::*;
use gpui::{AppContext, Bounds, Modifiers, TestAppContext, VisualTestContext};
use zuse_protocol::SessionStatus;
use zuse_protocol::zappers::{
    Zapper, ZapperIssue, ZapperIssueDetails, ZapperIssueOwner, ZapperWorker,
};

const WIDTH: f32 = 260.0;
const LONG: &str = "Drop the Needs you card from the Overview and keep its count in the strip";

struct SidebarHost(Entity<Shell>);

impl Render for SidebarHost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.0.update(cx, |shell, cx| {
            div()
                .w(px(WIDTH))
                .h(px(400.0))
                .child(shell.render_computer_zappers(&Theme::default(), cx))
        })
    }
}

fn zapper() -> Zapper {
    let worker = |chat: &str| ZapperWorker {
        chat_id: chat.into(),
        device_id: "local".into(),
        space_id: "repo".into(),
        objective: format!("Objective of {chat}"),
        followups: 0,
        queue_position: None,
    };
    let mut zapper: Zapper = serde_json::from_value(serde_json::json!({
        "id": "z", "revision": 1,
        "config": {
            "name": "zappers stuff", "purpose": "", "homeDeviceId": "local", "repositories": [],
            "coordinatorModel": {"harness": "mock", "model": null},
            "workerDeviceId": "local", "maxConcurrentWorkers": 2, "maxFollowups": 3
        },
        "status": "active", "coordinatorChatId": "zapper-z-0",
        "previousCoordinatorChats": [], "decisions": [], "workers": [],
    }))
    .unwrap();
    zapper.workers = vec![worker("linked"), worker("plain")];
    zapper.issues = vec![ZapperIssue {
        id: "drop-card".into(),
        number: 26,
        details: ZapperIssueDetails {
            title: LONG.into(),
            owner: Some(ZapperIssueOwner::Thread {
                chat_id: "linked".into(),
            }),
            ..Default::default()
        },
        created_at: 0,
        updated_at: 0,
        threads: vec!["linked".into()],
        pull_requests: vec![],
        activity: vec![],
    }];
    zapper
}

fn session(chat_id: &str, status: SessionStatus) -> zuse_protocol::Session {
    zuse_protocol::Session {
        last_completed_turn_automatic: false,
        last_completed_turn_at: None,
        last_urgent_at: None,
        last_completed_turn: None,
        chat_id: chat_id.into(),
        device_id: "local".into(),
        status,
        started_at: None,
        updated_at: Utc::now(),
        running_subagents: 0,
        awaiting_input: None,
        background_tasks: vec![],
        notice: None,
    }
}

fn setup(
    cx: &mut TestAppContext,
) -> (
    Entity<Shell>,
    &mut VisualTestContext,
    tokio::runtime::Runtime,
) {
    // The test engine's RPC client spawns onto a runtime.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let guard = runtime.enter();
    let dir = tempfile::tempdir().unwrap();
    cx.update(|cx| {
        gpui_base::init(cx);
        cx.set_global(Theme::default());
        crate::app_menus::init(cx);
        settings::init(UiSettings::default(), dir.path(), cx);
        crate::history::init(
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
            cx,
        );
    });
    let (host, cx) = cx.add_window_view(|_, cx| {
        SidebarHost(cx.new(|cx| {
            let state = cx.new(|_| AppState::new());
            let mut shell = Shell::new(
                state,
                EngineBootConfig {
                    target: None,
                    data_dir: dir.path().into(),
                    ipc_port: 0,
                    edge_url: "http://127.0.0.1:1".into(),
                    edge_token: None,
                    org_id: None,
                    workos_client_id: None,
                    default_harness: zuse_protocol::HarnessId::Mock,
                },
                cx,
            );
            shell.reduced_motion = true;
            shell.state.update(cx, |state, cx| {
                let (out, _) = tokio::sync::mpsc::channel(16);
                let (_, inbound) = tokio::sync::mpsc::channel(16);
                state.set_test_engine(
                    crate::state::EngineHandle::from_test_client(zuse_rpc::RpcClient::new(
                        out, inbound,
                    ))
                    .with_test_capabilities(&[zuse_protocol::zappers::CAPABILITY]),
                );
                state.workspace_scope = Some(WorkspaceScope::Local);
                state.local_device_id = Some("local".into());
                let at = Utc::now() - chrono::Duration::minutes(10);
                // The generated title the owner saw instead of the issue.
                state.chats = [
                    ("zapper-z-0", "zappers stuff"),
                    ("linked", "ZAP-26 in opcodehq/zuse"),
                    ("plain", "Tidy the release notes"),
                ]
                .into_iter()
                .map(|(id, title)| {
                    serde_json::from_value(serde_json::json!({
                        "id": id, "title": title, "deviceId": "local", "archived": false,
                        "createdAt": at, "lastMessageAt": at, "lastSeenAt": at,
                    }))
                    .unwrap()
                })
                .collect();
                state.zappers = vec![zapper()];
                cx.notify();
            });
            shell
        }))
    });
    drop(guard);
    let shell = host.read_with(cx, |host, _| host.0.clone());
    redraw(cx);
    (shell, cx, runtime)
}

fn redraw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear();
    });
}

fn sessions(
    shell: &Entity<Shell>,
    sessions: Vec<zuse_protocol::Session>,
    cx: &mut VisualTestContext,
) {
    shell.update(cx, |shell, cx| {
        shell.state.update(cx, |state, cx| {
            state.apply_sessions(sessions);
            cx.notify();
        })
    });
    redraw(cx);
}

/// Both threads working, so both stay listed (a finished one leaves).
fn working_threads(shell: &Entity<Shell>, cx: &mut VisualTestContext) {
    sessions(
        shell,
        vec![
            session("linked", SessionStatus::Working),
            session("plain", SessionStatus::Working),
        ],
        cx,
    );
}

fn bounds(selector: String, cx: &mut VisualTestContext) -> Option<Bounds<Pixels>> {
    // Selectors are looked up by `&'static str`.
    cx.debug_bounds(Box::leak(selector.into_boxed_str()))
}

fn row(chat: &str, cx: &mut VisualTestContext) -> Bounds<Pixels> {
    bounds(format!("zapper-thread-{chat}"), cx).expect("thread row")
}

fn label(chat: &str, cx: &mut VisualTestContext) -> Bounds<Pixels> {
    bounds(format!("zapper-thread-label-{chat}"), cx).expect("thread label")
}

fn actions(chat: &str, cx: &mut VisualTestContext) -> Bounds<Pixels> {
    bounds(format!("zapper-thread-actions-{chat}"), cx).expect("actions slot")
}

fn archive(chat: &str, cx: &mut VisualTestContext) -> Option<Bounds<Pixels>> {
    bounds(format!("zapper-sidebar-archive-{chat}"), cx)
}

fn dot(chat: &str, cx: &mut VisualTestContext) -> Bounds<Pixels> {
    bounds(format!("zapper-thread-dot-{chat}"), cx).expect("status dot")
}

fn hover(point: gpui::Point<Pixels>, cx: &mut VisualTestContext) {
    cx.simulate_mouse_move(point, None, Modifiers::none());
    redraw(cx);
}

/// Rows match the Projects thread rows: the same height and inset, the
/// status in the 20px avatar column, and one column for every row.
#[gpui::test]
fn thread_rows_share_the_projects_row_geometry_and_one_dot_column(cx: &mut TestAppContext) {
    let (shell, cx, _runtime) = setup(cx);
    working_threads(&shell, cx);
    for chat in ["linked", "plain"] {
        let row = row(chat, cx);
        let dot = dot(chat, cx);
        assert_eq!(row.size.height, px(SIDEBAR_ROW_SINGLE_HEIGHT), "{chat}");
        assert_eq!(
            dot.origin.x - row.origin.x,
            px(SIDEBAR_CARD_PAD_X),
            "{chat}"
        );
        assert_eq!(
            dot.size.width,
            px(spaces::SIDEBAR_PROJECT_AVATAR_SIZE),
            "{chat}"
        );
        assert_eq!(
            label(chat, cx).origin.x,
            dot.right() + px(8.0),
            "{chat}: the label starts one gap after the dot column"
        );
    }
    assert_eq!(dot("linked", cx).origin.x, dot("plain", cx).origin.x);
}

/// The archive button only exists while the row is hovered, and the label
/// truncates before its slot instead of running underneath it.
#[gpui::test]
fn archive_shows_on_hover_and_the_label_ends_before_it(cx: &mut TestAppContext) {
    let (shell, cx, _runtime) = setup(cx);
    working_threads(&shell, cx);
    let linked = row("linked", cx);
    // At rest: no archive button, yet its slot is reserved at the row's end.
    assert!(archive("linked", cx).is_none());
    assert!(archive("plain", cx).is_none());
    let slot = actions("linked", cx);
    assert!(
        label("linked", cx).right() <= slot.origin.x,
        "label overlaps the slot at rest"
    );
    assert_eq!(slot.right(), linked.right() - px(SIDEBAR_CARD_PAD_X));

    hover(linked.center(), cx);
    let button = archive("linked", cx).expect("archive shows on hover");
    assert!(
        archive("plain", cx).is_none(),
        "only the hovered row shows it"
    );
    let text = label("linked", cx);
    assert!(
        text.right() <= button.origin.x,
        "label {text:?} runs under the archive button {button:?}"
    );
    assert!(slot.contains(&button.center()));
    // The long label is cut, not wrapped onto a taller row.
    assert_eq!(row("linked", cx).size.height, px(SIDEBAR_ROW_SINGLE_HEIGHT));

    hover(row("plain", cx).center(), cx);
    assert!(archive("linked", cx).is_none());
    assert!(archive("plain", cx).is_some());

    hover(gpui::point(px(WIDTH / 2.0), px(390.0)), cx);
    assert!(archive("plain", cx).is_none());
}

/// The Zapper row's own spinner yields to its working threads underneath.
#[gpui::test]
fn the_zapper_row_has_no_spinner_while_a_thread_under_it_works(cx: &mut TestAppContext) {
    let (shell, cx, _runtime) = setup(cx);
    let spinner = |cx: &mut VisualTestContext| bounds("zapper-working-z".into(), cx).is_some();
    sessions(
        &shell,
        vec![
            session("zapper-z-0", SessionStatus::Working),
            session("linked", SessionStatus::Working),
        ],
        cx,
    );
    assert!(!spinner(cx), "duplicate spinner on the Zapper row");
    sessions(
        &shell,
        vec![
            session("zapper-z-0", SessionStatus::Working),
            session("linked", SessionStatus::Idle),
        ],
        cx,
    );
    assert!(spinner(cx), "the coordinator alone working still shows");
}

/// ZAP-15 reopened: a thread waiting on you wore the working colour. Each
/// row draws the shared mark for its own state.
#[gpui::test]
fn sidebar_rows_draw_the_shared_mark_for_each_state(cx: &mut TestAppContext) {
    let (shell, cx, _runtime) = setup(cx);
    sessions(
        &shell,
        vec![
            session("linked", SessionStatus::Working),
            session("plain", SessionStatus::AwaitingInput),
        ],
        cx,
    );
    assert!(bounds("zapper-thread-mark-linked-working".into(), cx).is_some());
    assert!(bounds("zapper-thread-mark-plain-needsYou".into(), cx).is_some());
    assert!(bounds("zapper-thread-mark-plain-working".into(), cx).is_none());
}
