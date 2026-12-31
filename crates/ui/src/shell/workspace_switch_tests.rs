//! What a person sees and what the engine is asked when they switch
//! workspaces, driven through the switcher card like a click or a shortcut.
use super::*;
use crate::state::EngineHandle;
use crate::state::watch_retry_tests::{ScriptedRpc, pump, runtime};
use gpui::{TestAppContext, WindowHandle};
use serde_json::{Value, json};
use zuse_rpc::{ClientFrame, ServerFrame};

fn status(organization: Option<&str>) -> Value {
    json!({"user":{"id":"alice","email":"alice@example.test"},"login":null,"error":null,"orgId":organization})
}

fn chat(id: &str) -> zuse_protocol::Chat {
    serde_json::from_value(
        json!({"id":id,"title":id,"deviceId":"local","archived":false,
        "createdAt":"2026-09-20T00:00:00Z"}),
    )
    .unwrap()
}

fn cloud_intern(id: &str) -> zuse_protocol::interns::Intern {
    zuse_protocol::interns::launch_placeholder(&json!({
        "internId": id, "commandId": format!("intern-launch-{id}"),
        "action": {"type": "create", "config": {"name": id, "purpose": "",
            "homeDeviceId": "cloud", "workerDeviceId": "cloud", "repositories": [],
            "coordinatorModel": {"harness": "mock", "model": "mock"},
            "maxConcurrentWorkers": 4, "maxFollowups": 3}}
    }))
    .unwrap()
}

struct App<'a> {
    window: WindowHandle<Shell>,
    rpc: ScriptedRpc,
    seen: Vec<ClientFrame>,
    runtime: &'a tokio::runtime::Runtime,
    /// Accepts connections and never answers, so a foreground attach that
    /// starts stays under way until the test attaches an engine itself.
    _daemon: std::net::TcpListener,
    _dir: tempfile::TempDir,
}

impl<'a> App<'a> {
    /// The app open in the personal workspace, listing "home-chat" and the
    /// cloud Intern "home-intern".
    fn open(runtime: &'a tokio::runtime::Runtime, cx: &mut TestAppContext) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let daemon = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = daemon.local_addr().unwrap().port();
        cx.update(|cx| {
            gpui_base::init(cx);
            gpui_tokio::init_from_handle(cx, runtime.handle().clone());
            cx.set_global(Theme::default());
            crate::app_menus::init(cx);
            crate::history::init(
                Default::default(),
                Default::default(),
                Default::default(),
                Default::default(),
                cx,
            );
            settings::init(Default::default(), dir.path(), cx);
        });
        let path = dir.path().to_path_buf();
        let window = cx.add_window(|_, cx| {
            let state = cx.new(|_| {
                let mut state = AppState::new();
                state.data_dir = Some(path.clone());
                state
            });
            crate::computers::claim_this_computer(&state, cx);
            Shell::new(
                state,
                EngineBootConfig {
                    target: None,
                    data_dir: path,
                    ipc_port: port,
                    edge_url: "http://127.0.0.1:1".into(),
                    edge_token: None,
                    org_id: None,
                    workos_client_id: None,
                    default_harness: zuse_protocol::HarnessId::Mock,
                },
                cx,
            )
        });
        let (rpc, _) = ScriptedRpc::new();
        let mut app = Self {
            window,
            rpc,
            seen: Vec::new(),
            runtime,
            _daemon: daemon,
            _dir: dir,
        };
        app.attach(cx);
        app.report(cx, None);
        app.list(cx, "home");
        app
    }

    fn update<R>(
        &self,
        cx: &mut TestAppContext,
        update: impl FnOnce(&mut Shell, &mut Window, &mut Context<Shell>) -> R,
    ) -> R {
        self.window.update(cx, update).unwrap()
    }

    fn pump(&mut self, cx: &mut TestAppContext) {
        pump(self.runtime, cx);
        self.seen.extend(self.rpc.requests());
    }

    /// The engine connection is up.
    fn attach(&mut self, cx: &mut TestAppContext) {
        let (rpc, client) = ScriptedRpc::new();
        self.rpc = rpc;
        self.seen.clear();
        let engine = EngineHandle::from_test_client(client).with_test_capabilities(&[
            zuse_engine::runtime_host::CAPABILITY,
            zuse_protocol::interns::CAPABILITY,
        ]);
        self.update(cx, |shell, _, cx| {
            shell
                .state
                .update(cx, |state, cx| state.attach_engine(engine, cx))
        });
        self.pump(cx);
    }

    fn asked(&self, method: &str) -> Vec<&ClientFrame> {
        self.seen
            .iter()
            .filter(|frame| frame.method.as_deref() == Some(method))
            .collect()
    }

    /// The engine says which workspace is open, on every account watch.
    fn report(&mut self, cx: &mut TestAppContext, organization: Option<&str>) {
        self.pump(cx);
        for frame in self.asked(methods::CLOUD_ACCOUNT_STATUS) {
            self.rpc.reply(ServerFrame {
                id: frame.id,
                item: Some(status(organization)),
                ..Default::default()
            });
        }
        self.pump(cx);
        self.update(cx, |shell, window, cx| {
            shell.ensure_workspace_identity(window, cx)
        });
        self.pump(cx);
    }

    /// Interns are on, and this account's are watched.
    fn watch_interns(&mut self, cx: &mut TestAppContext) {
        self.update(cx, |shell, _, cx| {
            settings::update(settings::SavePolicy::Immediate, cx, |settings| {
                settings.experimental_interns.insert("user:alice".into());
            });
            shell
                .state
                .update(cx, |state, cx| state.reconcile_intern_watches(cx));
        });
        self.pump(cx);
    }

    /// Answer the last read of the account's Intern computers: `organization`
    /// has none.
    fn no_interns_in(&mut self, cx: &mut TestAppContext, organization: Option<&str>) {
        self.pump(cx);
        let read = self.asked(zuse_protocol::methods::CLOUD_INTERN_COMPUTERS);
        let id = read.last().expect("the Interns are read").id;
        self.seen.clear();
        self.rpc.reply(ServerFrame {
            id,
            ok: Some(json!({"accountId":"alice","organizationId":organization,
                "internComputers":[]})),
            ..Default::default()
        });
        self.pump(cx);
    }

    /// Click the Intern `name`-intern in the list.
    fn open_intern(&self, cx: &mut TestAppContext, name: &str) {
        let chat = cloud_intern(&format!("{name}-intern")).coordinator_chat_id;
        self.update(cx, |shell, _, cx| {
            shell.open_intern_chat_on(crate::computers::LOCAL, chat, cx)
        });
    }

    /// The state of the computer `name`-intern lives on, once opened.
    fn intern_computer(&self, cx: &mut TestAppContext, name: &str) -> Option<Entity<AppState>> {
        let key = crate::computers::cloud_key(&format!("{name}-computer"));
        self.update(cx, |shell, _, _| shell.computers.client_of(&key))
    }

    /// The open workspace's lists arrived, each row named after it.
    fn list(&mut self, cx: &mut TestAppContext, name: &str) {
        let (chat, intern) = (
            chat(&format!("{name}-chat")),
            cloud_intern(&format!("{name}-intern")),
        );
        let computer = format!("{name}-computer");
        self.update(cx, |shell, _, cx| {
            shell.state.update(cx, |state, cx| {
                state.workspace_scope = Some(WorkspaceScope::Local);
                state.chats = vec![chat];
                state.chats_synced = true;
                state.spaces_synced = true;
                state
                    .cloud_intern_computers
                    .insert(intern.id.clone(), json!({"workspaceId":computer}));
                state
                    .cloud_intern_workspaces
                    .insert(intern.id.clone(), computer);
                state.interns = vec![intern];
                cx.notify();
            })
        });
    }

    /// Pick a workspace in the switcher. Nothing runs after it: what is on
    /// screen now is the next frame.
    fn pick(&self, cx: &mut TestAppContext, id: &str) {
        self.update(cx, |shell, _, cx| {
            let card = shell.workspace_card.clone().expect("the switcher is there");
            assert!(card.update(cx, |card, cx| card.select_workspace(id.into(), cx)));
        });
    }

    /// The chat and Intern rows on screen, and the workspace they are in.
    fn screen(&self, cx: &mut TestAppContext) -> (Option<String>, Vec<String>, Vec<String>) {
        self.update(cx, |shell, _, cx| {
            let state = shell.state.read(cx);
            assert!(
                matches!(state.gate(), crate::state::GatePhase::Ready),
                "no splash or sign-in card"
            );
            (
                state.cloud_organization_id().map(str::to_owned),
                state.chats.iter().map(|chat| chat.id.clone()).collect(),
                shell
                    .listed_interns(state, cx)
                    .map(|intern| intern.id.clone())
                    .collect(),
            )
        })
    }

    fn replacements(&self, cx: &mut TestAppContext) -> u64 {
        self.update(cx, |shell, _, cx| shell.state.read(cx).runtime_generation)
    }

    fn selections(&self) -> Vec<(u64, String)> {
        self.asked(methods::SELECT_ORG)
            .into_iter()
            .map(|frame| {
                let id = frame.params["organizationId"].as_str().unwrap_or_default();
                (frame.id, id.to_owned())
            })
            .collect()
    }

    fn answer(&mut self, cx: &mut TestAppContext, id: u64, result: Result<(), &str>) {
        self.rpc.reply(ServerFrame {
            id,
            ok: result.is_ok().then(|| json!({"profileChanged":true})),
            err: result.err().map(Into::into),
            ..Default::default()
        });
        self.pump(cx);
    }

    /// Switch and let the engine agree and attach.
    fn switch(&mut self, cx: &mut TestAppContext, id: &str) {
        self.pick(cx, id);
        self.pump(cx);
        let (request, _) = self.selections().pop().expect("the engine is asked");
        self.answer(cx, request, Ok(()));
        self.attach(cx);
        self.report(cx, (id != "personal").then_some(id));
    }
}

fn screen_of(organization: Option<&str>, name: &str) -> (Option<String>, Vec<String>, Vec<String>) {
    (
        organization.map(str::to_owned),
        vec![format!("{name}-chat")],
        vec![format!("{name}-intern")],
    )
}

/// The first frame after a pick is the target as it was last seen: no empty
/// lists, nothing of the workspace before, no "Loading Interns".
#[gpui::test]
fn the_first_frame_after_a_switch_is_the_target_snapshot(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _entered = runtime.enter();
    let mut app = App::open(&runtime, cx);
    app.switch(cx, "team");
    app.list(cx, "team");
    assert_eq!(app.screen(cx), screen_of(Some("team"), "team"));

    app.pick(cx, "personal");
    assert_eq!(app.screen(cx), screen_of(None, "home"));
    app.update(cx, |shell, _, cx| {
        assert!(shell.state.read(cx).engine().is_none(), "nothing replied");
        assert!(shell.state.read(cx).interns_seen());
    });

    app.pick(cx, "team");
    assert_eq!(app.screen(cx), screen_of(Some("team"), "team"));
}

/// Import from T3 Code lists the computers of the open workspace, so it never
/// stays open into another one: WSL belongs to the personal workspace only.
#[gpui::test]
fn the_t3_import_closes_with_its_workspace(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _entered = runtime.enter();
    let mut app = App::open(&runtime, cx);
    for workspace in ["team", "personal"] {
        app.update(cx, |shell, _, cx| {
            shell.open_t3_import(cx);
            assert!(shell.t3_import.read(cx).is_open());
        });
        app.switch(cx, workspace);
        app.update(cx, |shell, _, cx| {
            assert!(!shell.t3_import.read(cx).is_open(), "now in {workspace}");
        });
    }
}

/// An Intern's chat opened before is on screen in the first frame after the
/// return, also when Interns of the other workspace were opened meanwhile.
#[gpui::test]
fn an_opened_intern_is_there_after_a_switch_and_back(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _entered = runtime.enter();
    let mut app = App::open(&runtime, cx);
    app.watch_interns(cx);
    app.switch(cx, "team");
    app.list(cx, "team");
    app.open_intern(cx, "team");
    app.pump(cx);
    let opened = app.intern_computer(cx, "team").expect("its computer");
    let said: zuse_model::SessionMessageEntry = serde_json::from_value(json!({
        "id":"said","role":"user","parts":[{"kind":"text","id":"t","text":"Hello"}],
        "createdAt":1,"deviceId":"local"}))
    .unwrap();
    opened.update(cx, |state, cx| {
        state.apply_transcript(vec![said]);
        cx.notify();
    });

    app.switch(cx, "personal");
    app.open_intern(cx, "home");
    app.pump(cx);
    assert!(app.intern_computer(cx, "home").is_some());

    app.pick(cx, "team");
    app.open_intern(cx, "team");
    assert_eq!(app.intern_computer(cx, "team"), Some(opened.clone()));
    opened.read_with(cx, |state, _| {
        assert_eq!(state.transcript.len(), 1, "nothing loads again");
        assert!(state.selected_chat.is_some());
    });
}

/// An Intern clicked before the engine agreed to the switch opens on its own
/// computer, never as an empty chat on this one, and asks for nothing until
/// the engine has its workspace open.
#[gpui::test]
fn an_intern_clicked_during_a_switch_opens_on_its_computer(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _entered = runtime.enter();
    let mut app = App::open(&runtime, cx);
    app.watch_interns(cx);
    app.switch(cx, "team");
    app.list(cx, "team");
    app.switch(cx, "personal");

    app.pick(cx, "team");
    app.open_intern(cx, "team");
    app.pump(cx);
    app.update(cx, |shell, _, cx| {
        let front = shell.front_chat(cx).expect("a chat is in front");
        assert_eq!(front.computer, crate::computers::cloud_key("team-computer"));
    });
    let saved = |app: &App| {
        let read = app.asked(methods::CLOUD_HISTORY).into_iter();
        read.map(|frame| frame.params["expectedOrganizationId"].clone())
            .collect::<Vec<_>>()
    };
    assert!(saved(&app).is_empty(), "the engine has personal open");

    let (request, _) = app.selections().pop().unwrap();
    app.answer(cx, request, Ok(()));
    app.attach(cx);
    app.report(cx, Some("team"));
    assert_eq!(saved(&app).first(), Some(&json!("team")));
}

/// Only the open workspace's own list takes an Intern off the screen: not an
/// answer for another workspace, nor an account status that names nobody.
#[gpui::test]
fn interns_go_only_when_their_own_workspace_says_so(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _entered = runtime.enter();
    let mut app = App::open(&runtime, cx);
    app.watch_interns(cx);
    app.no_interns_in(cx, Some("team"));
    assert_eq!(app.screen(cx), screen_of(None, "home"));

    // Saved as it looks, then the account names nobody for a moment.
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(6));
    app.pump(cx);
    for status in [json!({"login":null,"error":null}), status(None)] {
        app.update(cx, |shell, _, cx| {
            shell.state.update(cx, |state, cx| {
                state.apply_cloud_account(status);
                state.reconcile_intern_watches(cx);
            })
        });
    }
    assert_eq!(app.screen(cx), screen_of(None, "home"));

    cx.executor()
        .advance_clock(std::time::Duration::from_secs(15));
    app.no_interns_in(cx, None);
    assert!(app.screen(cx).2.is_empty(), "its own list is the truth");
}

/// The engine names the new workspace twice, in its account status and in
/// its reply; the foreground is replaced once, when it was picked.
#[gpui::test]
fn one_switch_replaces_the_foreground_once(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _entered = runtime.enter();
    let mut app = App::open(&runtime, cx);
    let before = app.replacements(cx);
    // The reply first, the status after.
    app.switch(cx, "team");
    assert_eq!(app.replacements(cx), before + 1);

    // The status first, the reply after.
    app.pick(cx, "personal");
    app.pump(cx);
    let (request, _) = app.selections().pop().expect("the engine is asked");
    app.report(cx, None);
    app.answer(cx, request, Ok(()));
    app.attach(cx);
    app.report(cx, None);
    assert_eq!(app.replacements(cx), before + 2);
    assert!(
        app.selections().is_empty(),
        "the new engine is not asked again"
    );
}

/// "Switch to workspace 2" and "Next workspace" take the same path.
#[gpui::test]
fn shortcuts_switch_in_the_same_frame(cx: &mut TestAppContext) {
    use settings::keybindings::Command;
    let runtime = runtime();
    let _entered = runtime.enter();
    let mut app = App::open(&runtime, cx);
    let list = app.asked(methods::CLOUD_WORKSPACE_LIST).last().unwrap().id;
    app.rpc.reply(ServerFrame {
        id: list,
        ok: Some(
            json!({"accountId":"alice","organizationId":null,"data":{"workspaces":[
            {"id":"personal","legacy":true,"role":"owner","name":null},
            {"id":"team","name":"Team"}]}}),
        ),
        ..Default::default()
    });
    app.pump(cx);
    app.update(cx, |shell, window, cx| {
        shell.desktop_command(Command::SwitchWorkspace2, window, cx)
    });
    assert_eq!(app.screen(cx).0.as_deref(), Some("team"));
    app.update(cx, |shell, window, cx| {
        shell.desktop_command(Command::NextWorkspace, window, cx)
    });
    assert_eq!(app.screen(cx), screen_of(None, "home"));
    app.update(cx, |shell, window, cx| {
        shell.desktop_command(Command::SwitchWorkspace9, window, cx)
    });
    assert_eq!(app.screen(cx), screen_of(None, "home"));
}

/// Picks made while the engine is still answering: asked one at a time, the
/// last one stays on screen and the replies of the others change nothing.
#[gpui::test]
fn the_last_of_several_quick_switches_wins(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _entered = runtime.enter();
    let mut app = App::open(&runtime, cx);
    app.switch(cx, "team");
    app.list(cx, "team");

    app.pick(cx, "personal");
    app.pump(cx);
    app.pick(cx, "team");
    app.pump(cx);
    let asked = app.selections();
    assert_eq!(asked.len(), 1, "one request at a time: {asked:?}");
    assert_eq!(asked[0].1, "personal");

    app.answer(cx, asked[0].0, Ok(()));
    assert_eq!(app.screen(cx), screen_of(Some("team"), "team"));
    let asked = app.selections();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[1].1, "team");
    let replaced = app.replacements(cx);

    app.answer(cx, asked[1].0, Ok(()));
    app.attach(cx);
    app.report(cx, Some("team"));
    assert_eq!(app.screen(cx), screen_of(Some("team"), "team"));
    assert_eq!(app.replacements(cx), replaced);
}

/// A reply that belongs to the workspace before changes nothing on screen.
#[gpui::test]
fn replies_for_the_workspace_before_are_dropped(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _entered = runtime.enter();
    let mut app = App::open(&runtime, cx);
    app.switch(cx, "team");
    app.list(cx, "team");
    app.pump(cx);
    let asked: Vec<u64> = app
        .seen
        .iter()
        .filter(|frame| frame.method.as_deref() != Some(methods::SELECT_ORG))
        .map(|frame| frame.id)
        .collect();
    assert!(!asked.is_empty());

    app.pick(cx, "personal");
    for id in asked {
        app.rpc.reply(ServerFrame {
            id,
            err: Some("Your account changed. Reopen this view.".into()),
            ..Default::default()
        });
    }
    app.pump(cx);
    assert_eq!(app.screen(cx), screen_of(None, "home"));
    app.update(cx, |_, _, cx| {
        assert!(crate::toast::messages(cx).is_empty(), "no error is shown");
    });
}

/// The engine refuses the workspace: back to the one it still has open.
#[gpui::test]
fn a_refused_switch_returns_to_the_workspace_before(cx: &mut TestAppContext) {
    let runtime = runtime();
    let _entered = runtime.enter();
    let mut app = App::open(&runtime, cx);
    app.pick(cx, "team");
    app.pump(cx);
    let (request, _) = app.selections().pop().unwrap();
    app.answer(cx, request, Err("You are not a member."));
    assert_eq!(app.screen(cx), screen_of(None, "home"));
}

/// No workspace shortcut takes a key another shortcut has, on any platform.
#[test]
fn workspace_shortcuts_have_their_own_keys_on_every_platform() {
    use settings::keybindings::Command;
    let workspace = Command::WORKSPACES
        .into_iter()
        .chain([Command::NextWorkspace, Command::PrevWorkspace])
        .map(ShortcutId::Desktop);
    for mac in [true, false] {
        for id in workspace.clone() {
            let combo = id.default_combo_on(mac);
            assert!(!combo.is_empty());
            for other in ShortcutId::ALL.into_iter().filter(|other| *other != id) {
                assert_ne!(combo, other.default_combo_on(mac), "{id:?} and {other:?}");
            }
        }
    }
}
