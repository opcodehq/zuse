//! Native captures of Word, spreadsheet and book previews in the real Files
//! pane, read through an engine that owns a temporary project.
//!
//! Pass a directory for the captures. Set `FIXTURE_FILES` to a folder of
//! documents to look through those instead of the built-in samples.
#[path = "document-preview-fixture/samples.rs"]
mod samples;

use anyhow::{Context as _, Result};
use gpui::{
    AnyWindowHandle, AppContext, AsyncApp, Bounds, Context, Entity, IntoElement, Keystroke,
    Modifiers, MouseButton, PlatformInput, Render, Window, WindowBounds, WindowOptions, div, point,
    prelude::*, px, size,
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use zuse_ui::{
    EngineBootConfig,
    appearance::{self, AppearanceMode},
    files::FilesSurface,
    icons, settings, state,
    theme::Theme,
    theme_library, typography,
};

const CHAT: &str = "document-fixture";
const SIZE: (f32, f32) = (820., 760.);

struct Pane {
    files: Entity<FilesSurface>,
}

impl Render for Pane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(Theme::of(cx).bg)
            .child(self.files.clone())
    }
}

struct Stage {
    window: AnyWindowHandle,
    pane: gpui::WindowHandle<Pane>,
    state: Entity<state::AppState>,
    output: PathBuf,
}

impl Stage {
    async fn wait(&self, cx: &mut AsyncApp, millis: u64) -> Result<()> {
        // A window without a window manager draws only when it is told to.
        for _ in 0..millis.div_ceil(50) {
            self.window.update(cx, |_, window, cx| {
                window.refresh();
                window.draw(cx).clear();
                window.present_if_needed();
            })?;
            cx.background_executor()
                .timer(Duration::from_millis(50))
                .await;
        }
        Ok(())
    }

    async fn open(&self, path: &str, cx: &mut AsyncApp) -> Result<()> {
        let files = cx.new(|cx| {
            FilesSurface::new_editor(
                self.state.clone(),
                CHAT.into(),
                path.into(),
                false,
                1_000,
                13.,
                false,
                false,
                cx,
            )
        });
        self.pane.update(cx, |pane, _, cx| {
            files.update(cx, |files, cx| files.ensure_loaded(cx));
            pane.files = files;
            cx.notify();
        })?;
        self.wait(cx, 1_200).await
    }

    async fn capture(&self, name: &str, cx: &mut AsyncApp) -> Result<()> {
        self.wait(cx, 400).await?;
        let path = self.output.join(format!("{name}.png"));
        let image = self
            .window
            .update(cx, |_, window, _| window.render_to_image())?;
        match image {
            Ok(image) => image.save(&path)?,
            // X11 can't read a frame back, so take it from the display.
            Err(_) => {
                let script = concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/examples/private-secrets-fixture/capture.py"
                );
                let status = std::process::Command::new("python3")
                    .arg(script)
                    .arg(std::process::id().to_string())
                    .arg(&path)
                    .status()?;
                anyhow::ensure!(status.success(), "could not capture the window");
            }
        }
        println!("{}", path.display());
        Ok(())
    }

    fn event(&self, event: PlatformInput, cx: &mut AsyncApp) -> Result<()> {
        self.window.update(cx, |_, window, cx| {
            window.dispatch_event(event, cx);
        })
    }

    async fn point_at(&self, x: f32, y: f32, cx: &mut AsyncApp) -> Result<()> {
        let event = gpui::MouseMoveEvent {
            position: point(px(x), px(y)),
            pressed_button: None,
            modifiers: Modifiers::default(),
        };
        self.event(PlatformInput::MouseMove(event), cx)?;
        self.wait(cx, 400).await
    }

    async fn click(&self, x: f32, y: f32, cx: &mut AsyncApp) -> Result<()> {
        self.point_at(x, y, cx).await?;
        let (position, button) = (point(px(x), px(y)), MouseButton::Left);
        let down = gpui::MouseDownEvent {
            position,
            button,
            click_count: 1,
            ..Default::default()
        };
        let up = gpui::MouseUpEvent {
            position,
            button,
            click_count: 1,
            ..Default::default()
        };
        self.event(PlatformInput::MouseDown(down), cx)?;
        self.event(PlatformInput::MouseUp(up), cx)?;
        self.wait(cx, 600).await
    }

    async fn scroll(&self, x: f32, y: f32, cx: &mut AsyncApp) -> Result<()> {
        let event = gpui::ScrollWheelEvent {
            position: point(px(SIZE.0 / 2.), px(SIZE.1 / 2.)),
            delta: gpui::ScrollDelta::Pixels(point(px(-x), px(-y))),
            ..Default::default()
        };
        self.event(PlatformInput::ScrollWheel(event), cx)?;
        self.wait(cx, 400).await
    }

    async fn press(&self, key: &str, cx: &mut AsyncApp) -> Result<()> {
        let key = Keystroke::parse(key)?;
        self.window
            .update(cx, |_, window, cx| window.dispatch_keystroke(key, cx))?;
        self.wait(cx, 600).await
    }

    fn appearance(&self, mode: AppearanceMode, cx: &mut AsyncApp) {
        cx.update(|cx| appearance::set_mode(mode, cx));
    }

    async fn samples(&self, cx: &mut AsyncApp) -> Result<()> {
        let (middle, bottom) = (SIZE.0 / 2., SIZE.1 - 30.);
        self.open("harbour-survey.docx", cx).await?;
        self.capture("word", cx).await?;
        self.scroll(0., 560., cx).await?;
        self.capture("word-scrolled", cx).await?;
        self.appearance(AppearanceMode::Light, cx);
        self.capture("word-light", cx).await?;

        self.open("budget.xlsx", cx).await?;
        self.capture("sheet-light", cx).await?;
        self.appearance(AppearanceMode::Dark, cx);
        self.capture("sheet", cx).await?;
        // The tab of the second sheet, which takes a while to read.
        self.click(105., SIZE.1 - 18., cx).await?;
        self.wait(cx, 5_000).await?;
        self.scroll(700., 0., cx).await?;
        self.scroll(0., 5_000., cx).await?;
        self.capture("sheet-truncated", cx).await?;
        self.press("ctrl-pagedown", cx).await?;
        self.capture("sheet-empty", cx).await?;

        self.open("lighthouse.epub", cx).await?;
        self.point_at(middle, 300., cx).await?;
        self.capture("book-cover", cx).await?;
        self.press("right", cx).await?;
        self.capture("book-chapter", cx).await?;
        self.click(middle, bottom, cx).await?;
        self.capture("book-contents", cx).await?;
        self.press("down", cx).await?;
        self.press("enter", cx).await?;
        self.capture("book-anchor", cx).await?;
        self.press("right", cx).await?;
        self.scroll(0., 5_000., cx).await?;
        self.capture("book-end", cx).await?;
        self.appearance(AppearanceMode::Light, cx);
        self.capture("book-light", cx).await?;
        self.appearance(AppearanceMode::Dark, cx);

        self.open("damaged.docx", cx).await?;
        self.capture("damaged", cx).await
    }

    async fn folder(&self, project: &Path, cx: &mut AsyncApp) -> Result<()> {
        let mut names: Vec<String> = std::fs::read_dir(project)?
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .collect();
        names.sort();
        for name in names {
            self.open(&name, cx).await?;
            self.point_at(SIZE.0 / 2., 300., cx).await?;
            self.capture(&name, cx).await?;
            self.scroll(0., 900., cx).await?;
            self.capture(&format!("{name}-scrolled"), cx).await?;
        }
        Ok(())
    }
}

fn main() -> Result<()> {
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let output = PathBuf::from(std::env::args().nth(1).context("capture directory")?);
    std::fs::create_dir_all(&output)?;
    let temp = tempfile::tempdir()?;
    let given = std::env::var_os("FIXTURE_FILES").map(PathBuf::from);
    let project = given.clone().unwrap_or_else(|| temp.path().join("project"));
    std::fs::create_dir_all(&project)?;
    if given.is_none() {
        samples::write_all(&project)?;
    }

    let runtime = zuse_engine::runtime()?;
    let handle = runtime.handle().clone();
    let core = runtime.block_on(async {
        zuse_engine::EngineCore::assemble(
            &temp.path().join("engine"),
            Arc::new(zuse_engine::default_registry()),
            zuse_protocol::HarnessId::ClaudeCode,
            None,
        )
    })?;
    let cwd = project.to_string_lossy().into_owned();
    core.workspace.create_space(
        "project",
        &core.device_id,
        &cwd,
        Some("Harbour".into()),
        false,
    )?;
    core.workspace
        .create_chat(CHAT, Some("project"), None, None, Some(cwd))?;
    let ipc_port = std::net::TcpListener::bind("127.0.0.1:0")?
        .local_addr()?
        .port();
    let _ipc = runtime.block_on(zuse_engine::serve_ipc(ipc_port, core.rpc_service()))?;
    let boot = EngineBootConfig {
        target: None,
        data_dir: temp.path().join("ui"),
        ipc_port,
        edge_url: String::new(),
        edge_token: None,
        org_id: None,
        workos_client_id: None,
        default_harness: zuse_protocol::HarnessId::ClaudeCode,
    };

    let failure = Arc::new(Mutex::new(None));
    let result = failure.clone();
    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx| {
            gpui_tokio::init_from_handle(cx, handle);
            gpui_base::init(cx);
            let settings = settings::UiSettings::default();
            settings::init(settings.clone(), boot.data_dir.clone(), cx);
            let fonts = typography::register_fonts(cx);
            typography::init(
                settings.ui_font_family,
                settings.ui_font_size,
                settings.terminal_font_family,
                settings.terminal_font_size,
                settings.code_font_family,
                settings.code_font_size,
                fonts,
                cx,
            );
            theme_library::init(boot.data_dir.clone(), cx);
            appearance::init(
                AppearanceMode::Dark,
                settings.theme_selection,
                settings.accent,
                settings.surface,
                cx,
            );
            let state = cx.new(|_| state::AppState::new());
            state::AppState::bootstrap(state.clone(), boot, cx);
            let bounds = Bounds::new(point(px(20.), px(20.)), size(px(SIZE.0), px(SIZE.1)));
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            };
            let pane = cx
                .open_window(options, |_, cx| {
                    let files = cx.new(|cx| {
                        FilesSurface::new_explorer(state.clone(), CHAT.into(), false, cx)
                    });
                    cx.new(|_| Pane { files })
                })
                .expect("a window opens");
            cx.activate(true);
            cx.spawn(async move |cx| {
                let stage = Stage {
                    window: pane.into(),
                    pane,
                    state,
                    output,
                };
                let run = async {
                    let mut waited = 0;
                    while !stage.state.read_with(cx, |state, _| {
                        state.engine().is_some() && state.chats.iter().any(|chat| chat.id == CHAT)
                    }) {
                        anyhow::ensure!(waited < 200, "the engine did not connect");
                        waited += 1;
                        stage.wait(cx, 100).await?;
                    }
                    match &given {
                        Some(folder) => stage.folder(folder, cx).await,
                        None => stage.samples(cx).await,
                    }
                }
                .await;
                *result.lock().unwrap() = run.err();
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    runtime.block_on(core.shutdown());
    match failure.lock().unwrap().take() {
        Some(error) => Err(error),
        None => Ok(()),
    }
}
