//! Sensitive text shown and then hidden, in the real shell over a local
//! engine: a chat, a terminal and the providers in Settings. The keys,
//! addresses and amounts are made up, and no agent runs.
//!
//! Usage: `sensitive-text-fixture <directory>` writes `<screen>-shown.png`
//! and `<screen>-hidden.png` for each screen. `FIXTURE_THEME=light` uses the
//! light theme. `FIXTURE_HOLD_MS` keeps the window open afterwards, to click
//! around in it. `HOME=$(mktemp -d) SHELL=/bin/sh PS1='$ '` keeps your own
//! accounts and prompt out of the pictures.
use gpui::{
    AnyWindowHandle, AppContext, AsyncApp, Bounds, Keystroke, WindowBounds, WindowDecorations,
    WindowOptions, point, px, size,
};
use serde_json::json;
use std::{path::PathBuf, sync::Arc, time::Duration};
use zuse_ui::*;

/// Kept apart from the prefixes below, so that this file holds nothing a
/// secret scanner takes for a real key.
const KEY: &str = "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6";

fn env_file() -> String {
    format!(
        "ANTHROPIC_API_KEY=sk-ant-api03-{KEY}\n\
         DATABASE_PASSWORD=correct-horse-battery\n\
         REPORT_TO=maya@example.com\n\
         API_HOST=203.0.113.24\n\
         RETRIES=3\n"
    )
}

fn transcript(device: &str) -> serde_json::Value {
    let at = 1788900000000_i64;
    let request = format!(
        "The nightly report no longer reaches maya@example.com. This is the key it uses: \
         sk-ant-api03-{KEY}"
    );
    let answer = format!(
        "The key works. The worker on `203.0.113.24` still had the old one, so I updated its \
         `.env`:\n\n```sh\n{}```\n\nThe reports of September cost **$21.52** in all:\n\n\
         | Model | Runs | Cost |\n|---|---|---|\n| Sonnet | 412 | $18.40 |\n\
         | Haiku | 1,208 | $3.12 |\n",
        env_file()
    );
    json!([
        {"id": "u1", "role": "user", "createdAt": at, "deviceId": device,
         "parts": [{"id": "t", "kind": "text", "text": request}]},
        {"id": "a1", "role": "assistant", "createdAt": at + 1000, "deviceId": device,
         "status": "complete", "parts": [{"id": "p", "kind": "text", "text": answer}]},
    ])
}

/// Lets the app run for a while. Xvfb presents only the frames it is told to.
async fn run(window: AnyWindowHandle, ms: u64, cx: &mut AsyncApp) {
    const FRAME: u64 = 30;
    for _ in 0..ms / FRAME {
        let _ = window.update(cx, |_, window, cx| {
            window.refresh();
            window.draw(cx).clear();
            window.present_if_needed();
        });
        let timer = cx.background_executor().timer(Duration::from_millis(FRAME));
        timer.await;
    }
}

fn capture(path: PathBuf) {
    let status = std::process::Command::new("python3")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/examples/private-secrets-fixture/capture.py"
        ))
        .arg(std::process::id().to_string())
        .arg(path)
        .status()
        .expect("python3");
    assert!(status.success(), "capture failed");
}

fn port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

fn main() -> anyhow::Result<()> {
    let directory = PathBuf::from(std::env::args().nth(1).expect("output directory"));
    std::fs::create_dir_all(&directory)?;
    let temp = tempfile::tempdir()?;
    let project = temp.path().join("reports");
    std::fs::create_dir_all(&project)?;
    std::fs::write(project.join(".env"), env_file())?;
    let runtime = zuse_engine::runtime()?;
    let core = runtime.block_on(async {
        zuse_engine::EngineCore::assemble(
            &temp.path().join("engine"),
            Arc::new(zuse_engine::default_registry()),
            HarnessId::ClaudeCode,
            None,
        )
    })?;
    let cwd = project.to_string_lossy().into_owned();
    let name = Some("Reports".to_owned());
    core.workspace
        .create_space("project", &core.device_id, &cwd, name, false)?;
    core.workspace
        .create_chat("chat", Some("project"), None, None, Some(cwd))?;
    core.workspace
        .rename_chat("chat", "Report for maya@example.com")?;
    let ipc_port = port();
    let _ipc = runtime.block_on(zuse_engine::serve_ipc(ipc_port, core.rpc_service()))?;
    let data = temp.path().join("ui");
    std::fs::create_dir(&data)?;
    let boot = EngineBootConfig {
        target: None,
        data_dir: data.clone(),
        ipc_port,
        edge_url: String::new(),
        edge_token: None,
        org_id: None,
        workos_client_id: None,
        default_harness: HarnessId::ClaudeCode,
    };
    let handle = runtime.block_on(state::EngineHandle::bootstrap(boot.clone()))?;
    runtime.block_on(handle.client().call(
        zuse_protocol::methods::SAVE_INFERENCE_ENDPOINT,
        json!({"label": "Team gateway", "endpoint": "https://203.0.113.24/v1",
            "models": [{"id": "sonnet", "label": "Sonnet"}]}),
    ))?;
    let (chats, spaces) = (core.workspace.read_chats()?, core.workspace.read_spaces()?);
    let device = core.device_id.clone();

    let app = gpui_platform::application().with_assets(icons::Assets);
    app.run(move |cx| {
        gpui_tokio::init(cx);
        gpui_base::init(cx);
        let settings = settings::UiSettings::default();
        settings::init(settings.clone(), data.clone(), cx);
        let fonts = typography::register_fonts(cx);
        typography::init(
            settings.ui_font_family.clone(),
            settings.ui_font_size,
            settings.terminal_font_family.clone(),
            settings.terminal_font_size,
            settings.code_font_family.clone(),
            settings.code_font_size,
            fonts,
            cx,
        );
        theme_library::init(data.clone(), cx);
        let mode = if std::env::var("FIXTURE_THEME").as_deref() == Ok("light") {
            appearance::AppearanceMode::Light
        } else {
            appearance::AppearanceMode::Dark
        };
        appearance::init(
            mode,
            settings.theme_selection,
            settings.accent,
            settings.surface,
            cx,
        );
        history::init(
            settings.git_history_columns,
            settings.git_history_column_widths,
            settings.git_history_column_order,
            settings.git_history_author_display,
            cx,
        );
        composer::init(cx, settings.composer_send_behavior);
        terminal::panel::init(cx);
        app_menus::init(cx);
        let state = cx.new(|_| {
            let mut state = state::AppState::new();
            state.fixture_attachment_engine(handle);
            state.connection = zuse_protocol::view::ConnectionStatus::Ready;
            state.workspace_scope = Some(zuse_protocol::WorkspaceScope::Development);
            state.local_device_id = Some(device.clone());
            let computer = json!({"id": device, "name": "This device",
                "platform": std::env::consts::OS, "lastSeenAt": null});
            state.devices = vec![serde_json::from_value(computer).unwrap()];
            state.chats = chats;
            state.spaces = spaces;
            state.selected_chat = Some("chat".into());
            state.selected_space = Some("project".into());
            state.auto_selected = true;
            state.chats_synced = true;
            state.spaces_synced = true;
            state
        });
        let options = WindowOptions {
            window_background: theme::Theme::of(cx).window_background_appearance(),
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(0.), px(0.)),
                size(px(1180.), px(760.)),
            ))),
            window_decorations: Some(WindowDecorations::Client),
            ..Default::default()
        };
        let shell = cx
            .open_window(options, |_, cx| {
                cx.new(|cx| shell::Shell::new(state.clone(), boot, cx))
            })
            .unwrap();
        cx.activate(true);
        cx.spawn(async move |cx| {
            let window = AnyWindowHandle::from(shell);
            run(window, 1500, cx).await;
            state.update(cx, |state, cx| {
                let reset = serde_json::from_value(transcript(&device)).unwrap();
                state
                    .receive_transcript_frame(zuse_doc::TranscriptFrame::Reset { reset }, cx)
                    .unwrap();
                cx.notify();
            });
            for screen in ["chat", "terminal", "settings"] {
                let _ = shell.update(cx, |shell, window, cx| match screen {
                    "terminal" => {
                        window.dispatch_action(Box::new(terminal::panel::ToggleTerminal), cx)
                    }
                    "settings" => shell.fixture_review_route("settings/providers", cx),
                    _ => {}
                });
                run(window, 2000, cx).await;
                if screen == "terminal" {
                    let _ = window.update(cx, |_, window, cx| {
                        for key in ["c", "a", "t", "space", ".", "e", "n", "v", "enter"] {
                            window.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                        }
                    });
                    run(window, 1000, cx).await;
                }
                for (hidden, suffix) in [(false, "shown"), (true, "hidden")] {
                    cx.update(|cx| sensitive_text::set_hidden(hidden, cx));
                    run(window, 600, cx).await;
                    capture(directory.join(format!("{screen}-{suffix}.png")));
                }
                cx.update(|cx| sensitive_text::set_hidden(false, cx));
            }
            let hold = std::env::var("FIXTURE_HOLD_MS").ok();
            run(window, hold.and_then(|ms| ms.parse().ok()).unwrap_or(0), cx).await;
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    runtime.block_on(core.shutdown());
    Ok(())
}
