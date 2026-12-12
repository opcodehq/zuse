#[path = "website-fixture/merchant.rs"]
mod merchant;

use gpui::{
    AnyWindowHandle, AsyncApp, Bounds, Context, Entity, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use merchant::Merchant;
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use zuse_engine::{
    profile::EngineProfile,
    website::{Site, watch_requests},
};
use zuse_ui::*;

struct Fixture(Entity<composer::Composer>);

impl Render for Fixture {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::of(cx);
        div()
            .size_full()
            .bg(theme.surface)
            .text_color(theme.text)
            .font_family(theme.font_sans.clone())
            .p(px(16.))
            .flex()
            .flex_col()
            .justify_end()
            .child(self.0.clone())
    }
}

struct Scenario {
    merchant: Merchant,
    profile: PathBuf,
    output: PathBuf,
    window: AnyWindowHandle,
    runtime: tokio::runtime::Handle,
    state: Entity<state::AppState>,
    port: u16,
}

async fn frame(cx: &mut AsyncApp) {
    cx.background_executor()
        .timer(Duration::from_millis(180))
        .await;
}

impl Scenario {
    async fn open(&self, host: &str, path: &str, cx: &mut AsyncApp) -> JoinHandle<&'static str> {
        let mut changes = watch_requests();
        let url = format!("https://{host}:{}/{path}", self.port);
        let site = Site {
            profile: self.profile.clone(),
            owner: None,
            zapper_id: "orchard".into(),
            name: "Garden shop".into(),
            chat: "garden".into(),
            url: Site::parse_url(&url).unwrap(),
            purpose: "Prepare my garden supply order".into(),
            kind: match path {
                "missing" | "unclear" => "checkout",
                _ => path,
            }
            .into(),
        };
        let client = self.merchant.client(host);
        let task = self.runtime.spawn(async move {
            tokio::time::timeout(
                Duration::from_secs(40),
                site.request(client, CancellationToken::new(), || true),
            )
            .await
            .unwrap()
        });
        if path != "missing" {
            self.runtime
                .spawn(async move {
                    drop(
                        tokio::time::timeout(
                            Duration::from_secs(10),
                            changes.wait_for(|pending| !pending.is_empty()),
                        )
                        .await
                        .unwrap()
                        .unwrap(),
                    );
                })
                .await
                .unwrap();
            frame(cx).await;
        }
        task
    }

    async fn click(&self, name: &str, cx: &mut AsyncApp) {
        let position = composer::website_target(name).expect(name);
        self.window
            .update(cx, |_, w, cx| {
                w.dispatch_event(
                    gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                        position,
                        pressed_button: None,
                        modifiers: Default::default(),
                    }),
                    cx,
                );
                for click_count in 1..=if name == "website-confirm" { 2 } else { 1 } {
                    w.dispatch_event(
                        gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                            position,
                            button: gpui::MouseButton::Left,
                            click_count,
                            ..Default::default()
                        }),
                        cx,
                    );
                    w.dispatch_event(
                        gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                            position,
                            button: gpui::MouseButton::Left,
                            click_count,
                            ..Default::default()
                        }),
                        cx,
                    );
                }
            })
            .unwrap();
        frame(cx).await;
    }

    async fn type_in(&self, name: &str, text: &str, cx: &mut AsyncApp) {
        self.click(name, cx).await;
        self.window
            .update(cx, |_, w, cx| {
                for ch in text.chars() {
                    assert!(
                        w.dispatch_keystroke(gpui::Keystroke::parse(&ch.to_string()).unwrap(), cx)
                    );
                }
            })
            .unwrap();
        frame(cx).await;
    }

    async fn capture(&self, name: &str, cx: &mut AsyncApp) {
        frame(cx).await;
        let path = self.output.join(name);
        self.window
            .update(cx, |_, w, cx| {
                w.draw(cx).clear();
                w.present_if_needed();
                if let Ok(image) = w.render_to_image() {
                    image.save(&path).unwrap();
                } else {
                    assert!(cfg!(target_os = "linux"));
                    assert!(
                        std::process::Command::new("python3")
                            .arg(concat!(
                                env!("CARGO_MANIFEST_DIR"),
                                "/examples/private-secrets-fixture/capture.py"
                            ))
                            .arg(std::process::id().to_string())
                            .arg(path)
                            .status()
                            .unwrap()
                            .success()
                    );
                }
            })
            .unwrap();
    }

    async fn review(&self, path: &str, cx: &mut AsyncApp) -> JoinHandle<&'static str> {
        let task = self.open("shop.test", path, cx).await;
        self.type_in("website-field-0", "4242424242424242", cx)
            .await;
        self.type_in("website-field-1", "777", cx).await;
        self.click("website-review", cx).await;
        self.window
            .update(cx, |_, w, cx| {
                w.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx);
            })
            .unwrap();
        frame(cx).await;
        assert!(composer::website_target("website-confirm").is_some());
        task
    }

    async fn run(&self, save: bool, cx: &mut AsyncApp) {
        let posts = &self.merchant.posts;
        let login = self.open("shop.test", "login", cx).await;
        if save {
            self.click("website-save", cx).await;
            self.type_in("website-passphrase", "localgardenphrase", cx)
                .await;
            self.type_in("website-field-0", "gardener", cx).await;
            self.type_in("website-field-1", "syntheticpass", cx).await;
            self.type_in("website-field-2", "846253", cx).await;
            self.capture("entry.png", cx).await;
            assert!(posts.lock().unwrap().is_empty());
            self.click("website-send", cx).await;
            assert_eq!(login.await.unwrap(), "submitted");
            assert!(
                posts.lock().unwrap().as_slice()
                    == ["username=gardener&current-password=syntheticpass&otp=846253"]
            );
            let data = std::fs::read(self.profile.join("website-vault.sqlite")).unwrap();
            for secret in ["syntheticpass", "localgardenphrase", "846253", "gardener"] {
                assert!(!data.windows(secret.len()).any(|w| w == secret.as_bytes()));
            }
            let lost = self.open("shop.test", "unclear", cx).await;
            self.click("website-save", cx).await;
            self.type_in("website-passphrase", "localcardphrase", cx)
                .await;
            self.type_in("website-field-0", "4242424242424242", cx)
                .await;
            self.type_in("website-field-1", "777", cx).await;
            self.click("website-review", cx).await;
            assert_eq!(posts.lock().unwrap().len(), 1);
            self.click("website-confirm", cx).await;
            assert_eq!(lost.await.unwrap(), "uncertain");
            let posts = posts.lock().unwrap();
            assert_eq!(posts.len(), 2);
            assert!(posts[1] == "cc-number=4242424242424242&cc-csc=777");
            return;
        }
        self.type_in("website-passphrase", "incorrectphrase", cx)
            .await;
        self.click("website-unlock", cx).await;
        cx.background_executor().timer(Duration::from_secs(2)).await;
        assert!(composer::website_target("website-field-0").is_some());
        self.type_in("website-passphrase", "localgardenphrase", cx)
            .await;
        self.click("website-unlock", cx).await;
        cx.background_executor().timer(Duration::from_secs(2)).await;
        assert!(composer::website_target("website-field-0").is_none());
        self.capture("reuse.png", cx).await;
        self.click("website-send", cx).await;
        assert!(posts.lock().unwrap().is_empty());
        self.type_in("website-field-2", "752301", cx).await;
        self.click("website-send", cx).await;
        assert_eq!(login.await.unwrap(), "submitted");
        assert!(
            posts.lock().unwrap().as_slice()
                == ["username=gardener&current-password=syntheticpass&otp=752301"]
        );
        let other = self.open("other.test", "login", cx).await;
        assert!(composer::website_target("website-unlock").is_none());
        self.click("website-decline", cx).await;
        assert_eq!(other.await.unwrap(), "cancelled");
        let forget = self.open("shop.test", "login", cx).await;
        self.click("website-forget", cx).await;
        self.click("website-decline", cx).await;
        assert_eq!(forget.await.unwrap(), "cancelled");
        let reopen = self.open("shop.test", "login", cx).await;
        assert!(composer::website_target("website-unlock").is_none());
        self.click("website-decline", cx).await;
        assert_eq!(reopen.await.unwrap(), "cancelled");
        assert_eq!(
            self.open("shop.test", "missing", cx).await.await.unwrap(),
            "unsupported"
        );
        let declined = self.review("checkout", cx).await;
        self.click("website-back", cx).await;
        self.click("website-decline", cx).await;
        assert_eq!(declined.await.unwrap(), "cancelled");
        let away = self.review("checkout", cx).await;
        self.state.update(cx, |state, cx| {
            state.selected_chat = None;
            cx.notify();
        });
        frame(cx).await;
        assert_eq!(away.await.unwrap(), "cancelled");
        self.state.update(cx, |state, cx| {
            state.selected_chat = Some("garden".into());
            cx.notify();
        });
        frame(cx).await;
        let changed = self.review("checkout", cx).await;
        *self.merchant.total.lock().unwrap() = "35.95".into();
        self.click("website-confirm", cx).await;
        assert_eq!(changed.await.unwrap(), "changed");
        let payment = self.review("checkout", cx).await;
        self.capture("checkout.png", cx).await;
        assert_eq!(posts.lock().unwrap().len(), 1);
        self.click("website-confirm", cx).await;
        assert_eq!(payment.await.unwrap(), "completed");
        assert!(posts.lock().unwrap()[1] == "cc-number=4242424242424242&cc-csc=777");
        let repeat = self.review("checkout", cx).await;
        self.click("website-confirm", cx).await;
        assert_eq!(repeat.await.unwrap(), "blocked");
        assert_eq!(posts.lock().unwrap().len(), 2);
        let rejected = self.open("shop.test", "fields", cx).await;
        self.type_in("website-field-0", "privatecustomer", cx).await;
        self.click("website-send", cx).await;
        assert_eq!(rejected.await.unwrap(), "unconfirmed");
        assert!(posts.lock().unwrap()[2] == "member=privatecustomer");
        let lost = self.open("shop.test", "unclear", cx).await;
        self.type_in("website-passphrase", "localcardphrase", cx)
            .await;
        self.click("website-unlock", cx).await;
        cx.background_executor().timer(Duration::from_secs(2)).await;
        assert!(composer::website_target("website-field-0").is_none());
        self.click("website-review", cx).await;
        assert!(composer::website_target("website-confirm").is_none());
        self.type_in("website-field-1", "989", cx).await;
        self.click("website-review", cx).await;
        self.click("website-confirm", cx).await;
        assert_eq!(lost.await.unwrap(), "blocked");
        assert_eq!(posts.lock().unwrap().len(), 3);
        self.state
            .read_with(cx, |s, _| assert!(s.transcript.is_empty()));
    }
}

fn port() -> u16 {
    std::net::TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

async fn access(core: &zuse_engine::EngineCore) {
    use zuse_mcp::{Origin, Tools, Zuse};
    let token = core.zappers.grant("garden");
    for coordinator in [false, true] {
        let origin = Origin {
            chat_id: Some("garden".into()),
            device_id: Some(core.device_id.clone()),
        };
        let client = Zuse::with_client(zuse_rpc::memory_client(core.rpc_service()), origin)
            .with_control_context(Some(token.clone()), coordinator)
            .with_worker_context(!coordinator);
        let tools = Tools::new(Arc::new(client));
        assert_eq!(tools.has("zapper_website"), coordinator);
        let args = serde_json::json!({
            "zapperId":"orchard", "purpose":"Prepare my order",
            "url":"https://shop.test/checkout", "kind":"checkout"
        });
        assert!(tools.call("zapper_website", args).await.is_err());
        assert!(watch_requests().borrow().is_empty());
    }
}

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let output = PathBuf::from(args.next().expect("capture directory"));
    std::fs::create_dir_all(&output)?;
    let Some(root) = args.next() else {
        let temp = tempfile::tempdir()?;
        let port = port().to_string();
        for stage in ["save", "reopen"] {
            let result = std::process::Command::new(std::env::current_exe()?)
                .arg(&output)
                .arg(temp.path())
                .arg(&port)
                .arg(stage)
                .status()?;
            anyhow::ensure!(result.success(), "Website scenario failed at {stage}");
        }
        return Ok(());
    };
    let data = PathBuf::from(root);
    let site_port: u16 = args.next().unwrap().to_str().unwrap().parse()?;
    let save = args.next().unwrap() == "save";
    let runtime = zuse_engine::runtime()?;
    let merchant = runtime.block_on(Merchant::start(site_port));
    let profile = EngineProfile::local(&data)?;
    let store = profile.store_root().to_owned();
    let core = runtime.block_on(async {
        zuse_engine::EngineCore::assemble_with_profile(
            profile,
            Arc::new(zuse_engine::default_registry()),
            zuse_protocol::HarnessId::ClaudeCode,
            None,
        )
    })?;
    let ipc_port = port();
    let _ipc = runtime.block_on(zuse_engine::serve_ipc(ipc_port, core.rpc_service()))?;
    runtime.block_on(access(&core));
    let engine = runtime.block_on(state::EngineHandle::bootstrap(state::EngineBootConfig {
        target: None,
        data_dir: data.clone(),
        ipc_port,
        edge_url: String::new(),
        edge_token: None,
        org_id: None,
        workos_client_id: None,
        default_harness: zuse_protocol::HarnessId::ClaudeCode,
    }))?;
    let device = core.device_id.clone();
    let handle = runtime.handle().clone();
    let complete = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let success = complete.clone();
    let _guard = runtime.enter();
    gpui_platform::application().with_assets(icons::Assets).run(move |cx| {
        gpui_tokio::init_from_handle(cx, handle.clone());
        gpui_base::init(cx);
        let prefs = settings::UiSettings::default();
        settings::init(prefs.clone(), data.clone(), cx);
        let fonts = typography::register_fonts(cx);
        typography::init(prefs.ui_font_family.clone(), prefs.ui_font_size, prefs.terminal_font_family.clone(), prefs.terminal_font_size, prefs.code_font_family.clone(), prefs.code_font_size, fonts, cx);
        theme_library::init(data, cx);
        appearance::init(appearance::AppearanceMode::Dark, prefs.theme_selection, prefs.accent, prefs.surface, cx);
        composer::init(cx, prefs.composer_send_behavior);
        app_menus::init(cx);
        let state = cx.new(|_| {
            let mut state = state::AppState::new();
            state.fixture_attachment_engine(engine);
            state.connection = zuse_protocol::view::ConnectionStatus::Ready;
            state.workspace_scope = Some(zuse_protocol::WorkspaceScope::Local);
            state.local_device_id = Some(device.clone());
            state.selected_chat = Some("garden".into());
            state.chats = serde_json::from_value(serde_json::json!([{"id":"garden","deviceId":device,"spaceId":null,"title":"Garden shop","archived":false,"createdAt":"2026-10-29T00:00:00Z","config":{"harness":"claude-code","sandbox":"workspace-write"}}])).unwrap();
            state
        });
        let view = cx.new(|cx| composer::Composer::new(state.clone(), cx));
        let window = cx.open_window(WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(gpui::point(px(0.), px(0.)), size(px(440.), px(960.))))),
            ..Default::default()
        }, |_, cx| cx.new(|_| Fixture(view))).unwrap();
        let scenario = Scenario { merchant, profile: store, output, window: window.into(), runtime: handle, state, port: site_port };
        cx.activate(true);
        cx.spawn(async move |cx| {
            frame(cx).await;
            scenario.run(save, cx).await;
            success.store(true, std::sync::atomic::Ordering::Release);
            cx.update(|cx| cx.quit());
        }).detach();
    });
    anyhow::ensure!(
        complete.load(std::sync::atomic::Ordering::Acquire),
        "Scenario did not finish"
    );
    Ok(())
}
