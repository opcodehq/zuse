//! Native visual QA for Zuse Review in the pull request pane: a real engine seeded with a
//! finished review run (run.json + the reviewer's report.json), the real PR through the
//! local `gh`, then the Overview section and a finding opened in the Code tab.
//!
//!   cargo run -p zuse-ui --example zuse-review-fixture \
//!     --features pull-request-fixture -- <output-dir> <owner/repo> <number> <report.json> <head-oid>
//!
//! On Linux, run it on its own X display with a window manager; Python's Pillow
//! captures the window:
//!
//!   Xvfb :99 -screen 0 1400x900x24 & DISPLAY=:99 openbox &
//!   WAYLAND_DISPLAY= DISPLAY=:99 cargo run …
use gpui::{AppContext, AsyncApp, Bounds, WindowBounds, WindowOptions, px, size};
use std::{path::PathBuf, sync::Arc, time::Duration};
use zuse_ui::*;

async fn pause(cx: &mut AsyncApp, ms: u64) {
    cx.background_executor()
        .timer(Duration::from_millis(ms))
        .await;
}

fn capture(
    window: gpui::AnyWindowHandle,
    cx: &mut AsyncApp,
    directory: &std::path::Path,
    name: &str,
) -> anyhow::Result<()> {
    let path = directory.join(format!("{name}.png"));
    // Present the current scene, then grab the window's area from the X display.
    let (bounds, scale) = window.update(cx, |_, w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
        (w.bounds(), w.scale_factor())
    })?;
    std::thread::sleep(Duration::from_millis(250));
    let [x, y, w, h] = [
        f32::from(bounds.origin.x),
        f32::from(bounds.origin.y),
        f32::from(bounds.size.width),
        f32::from(bounds.size.height),
    ]
    .map(|v| (v * scale).round() as i64);
    let status = std::process::Command::new("python3")
        .args([
            "-c",
            "import os,sys;from PIL import ImageGrab;x,y,w,h=map(int,sys.argv[1:5]);ImageGrab.grab(xdisplay=os.environ['DISPLAY'],bbox=(x,y,x+w,y+h)).save(sys.argv[5])",
            &x.to_string(),
            &y.to_string(),
            &w.to_string(),
            &h.to_string(),
        ])
        .arg(&path)
        .status()?;
    anyhow::ensure!(status.success(), "screenshot capture failed");
    Ok(())
}

fn port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let mut args = std::env::args().skip(1);
    let output = PathBuf::from(args.next().expect("output directory"));
    let repository = args.next().expect("owner/repo");
    let number = args.next().expect("number");
    let report_path = PathBuf::from(args.next().expect("report.json"));
    let head = args.next().expect("head oid");
    std::fs::create_dir_all(&output)?;
    let temp = tempfile::tempdir()?;
    let url = format!("https://github.com/{repository}/pull/{number}");

    // A finished run the engine loads at startup.
    let report: serde_json::Value = serde_json::from_slice(&std::fs::read(&report_path)?)?;
    let first = report["findings"][0]["candidate"]["location"].clone();
    // Seeded like a run from before the posted record: Medium-or-worse counts as posted.
    let posted = report["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| {
            matches!(
                f["candidate"]["severity"].as_str(),
                Some("critical" | "high" | "medium")
            )
        })
        .count();
    let id = "7a1c3f0e-2b9d-4c51-9a77-1f0d5e6b8c21";
    for root in [temp.path().join("engine"), temp.path().join("engine/data")] {
        let dir = root.join("code-reviews").join(id);
        std::fs::create_dir_all(&dir)?;
        for d in [root.join("code-reviews"), dir.clone()] {
            std::process::Command::new("chmod")
                .args(["700", &d.to_string_lossy()])
                .status()?;
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis() as i64;
        let run = serde_json::json!({
            "id": id,
            "request": {"requestId": id, "url": url, "backend": "codex", "accountId": null, "model": null},
            "stage": "complete", "createdAt": now - 600_000, "updatedAt": now - 60_000,
            "head": head, "summary": report["summary"], "findings": posted,
            "error": null, "activity": [], "reviewUrl": format!("{url}#pullrequestreview-1")
        });
        std::fs::write(dir.join("run.json"), serde_json::to_vec(&run)?)?;
        std::fs::write(dir.join("report.json"), serde_json::to_vec(&report)?)?;
    }

    let runtime = tokio::runtime::Runtime::new()?;
    let core = runtime.block_on(async {
        zuse_engine::EngineCore::assemble(
            &temp.path().join("engine"),
            Arc::new(zuse_engine::default_registry()),
            zuse_protocol::HarnessId::ClaudeCode,
            None,
        )
    })?;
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
        default_harness: zuse_protocol::HarnessId::ClaudeCode,
    };
    let handle = runtime.block_on(state::EngineHandle::bootstrap(boot.clone()))?;
    let device = core.device_id.clone();
    let failure = Arc::new(std::sync::Mutex::new(None));
    let result = failure.clone();
    // SAFETY: set before any other thread starts.
    unsafe { std::env::set_var("ZUSE_OPEN_ROUTE", "pull-requests") };
    let application = gpui_platform::application().with_assets(icons::Assets);
    application.run(move |cx| {
        gpui_tokio::init(cx);
        gpui_base::init(cx);
        let mut settings = settings::UiSettings::default();
        settings.onboarding_completed = true;
        settings.desktop_import_dismissed = true;
        settings.last_pull_request_repository = Some(repository.clone());
        settings.pull_request_destination = settings::PullRequestDestination::Native;
        settings.surface = zuse_theme::SurfacePreference::Frosted;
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
        appearance::init(
            appearance::AppearanceMode::Dark,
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
            let mut s = state::AppState::new();
            s.fixture_attachment_engine(handle);
            s.connection = zuse_protocol::view::ConnectionStatus::Ready;
            s.workspace_scope = Some(zuse_protocol::WorkspaceScope::Development);
            s.local_device_id = Some(device.clone());
            s.devices = vec![
                serde_json::from_value(serde_json::json!({
                    "id": device, "name": "This device",
                    "platform": std::env::consts::OS, "lastSeenAt": null
                }))
                .unwrap(),
            ];
            s.auto_selected = true;
            s.chats_synced = true;
            s.spaces_synced = true;
            s
        });
        let window = cx
            .open_window(
                WindowOptions {
                    window_background: theme::Theme::of(cx).window_background_appearance(),
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        gpui::point(px(40.), px(40.)),
                        size(px(1320.), px(848.)),
                    ))),
                    focus: false,
                    show: true,
                    ..Default::default()
                },
                |_, cx| cx.new(|cx| shell::Shell::new(state.clone(), boot, cx)),
            )
            .unwrap();
        state.update(cx, |_, cx| cx.notify());
        cx.spawn(async move |cx| {
            let run: anyhow::Result<()> = async {
                let any = window.into();
                let shot = |cx: &mut AsyncApp, name: &str| capture(any, cx, &output, name);
                pause(cx, 4000).await;
                window.update(cx, |_, w, cx| {
                    w.dispatch_action(
                        Box::new(pull_request_detail::OpenPullRequest(url.clone(), None)),
                        cx,
                    )
                })?;
                pause(cx, 9000).await;
                let detail = window
                    .update(cx, |s, _, _| s.fixture_pull_request_detail())?
                    .ok_or_else(|| anyhow::anyhow!("detail did not open"))?;
                window.update(cx, |s, _, cx| s.fixture_pull_request_pane_width(560.0, cx))?;
                pause(cx, 4000).await;
                let path = first["path"].as_str().unwrap_or_default().to_owned();
                let line = first["start_line"].as_u64().unwrap_or(1) as u32;
                let end = first["end_line"].as_u64().unwrap_or(line as u64) as u32;
                detail.update(cx, |d, cx| d.fixture_open_finding(&path, line, end, cx));
                pause(cx, 10000).await;
                shot(cx, "02-finding-in-code-dark")?;
                Ok(())
            }
            .await;
            if let Err(error) = run {
                eprintln!("zuse review fixture failed: {error:#}");
                *result.lock().unwrap() = Some(format!("{error:#}"));
            }
            let _ = window.update(cx, |_, w, _| w.remove_window());
            pause(cx, 100).await;
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    runtime.block_on(core.shutdown());
    if let Some(error) = failure.lock().unwrap().take() {
        anyhow::bail!(error);
    }
    Ok(())
}
