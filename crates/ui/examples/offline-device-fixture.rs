//! A computer that isn't connected, for screenshots of how it reads.
//!
//! Usage: `offline-device-fixture <out.png> <chat|restored> [light]`
//! - `chat`: an open chat whose device stopped checking in while a
//!   background shell was still running on it.
//! - `restored`: a saved paired computer reopened at launch while nothing
//!   answers at its address. Its cached projects, chats and open chat show.
//!
//! Captures once and exits. No agent runs.
use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};
use serde_json::json;
use std::sync::Arc;
use zuse_ui::*;

fn port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Save a paired computer the way the app does, with its sidebar snapshot
/// and the open chat it last cached. Nothing listens at its address, so it
/// fails to open the way an asleep or offline computer does.
fn save_offline_computer(
    data: &std::path::Path,
    now: chrono::DateTime<chrono::Utc>,
) -> anyhow::Result<()> {
    use sha2::Digest as _;
    use std::os::unix::fs::PermissionsExt as _;
    let target = zuse_remote::PairedTarget::for_route(
        &format!("http://127.0.0.1:{}", port()),
        zuse_remote::Invitation::generate()?,
    )?;
    let key = format!(
        "paired:{}:{}",
        target.origin(),
        target.invitation().id.as_str()
    );
    let created = now - chrono::TimeDelta::days(2);
    let chat = |id: &str, title: &str, minutes: i64| {
        json!({"id": id, "deviceId": "studio", "spaceId": "site", "title": title,
               "archived": false, "createdAt": created,
               "lastMessageAt": now - chrono::TimeDelta::minutes(minutes)})
    };
    let registry = json!({
        "version": 1,
        "active": key,
        "computers": [{
            "key": key, "label": "Studio",
            "recipe": {"kind": "paired", "link": target.export_link()?},
            "snapshot": {
                "device": "studio",
                "spaces": [{"id": "site", "deviceId": "studio", "path": "/Users/me/site",
                            "name": "site", "createdAt": created}],
                "chats": [
                    chat("deploy", "Fix the deploy preview", 42),
                    chat("pricing", "Pricing page copy", 180),
                ],
                "selected": "deploy",
            },
        }],
    });
    let private = |path: &std::path::Path, value: &serde_json::Value| -> anyhow::Result<()> {
        std::fs::write(path, serde_json::to_vec(value)?)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        Ok(())
    };
    private(&data.join("computer-connections.json"), &registry)?;
    let at = (now - chrono::TimeDelta::minutes(44)).timestamp_millis();
    let transcripts = data.join("computer-transcripts");
    std::fs::create_dir_all(&transcripts)?;
    private(
        &transcripts.join(format!("{:x}.json", sha2::Sha256::digest(key.as_bytes()))),
        &json!({"chat": "deploy", "entries": [
            {"id": "u1", "role": "user", "createdAt": at, "deviceId": "studio",
             "parts": [{"id": "t", "kind": "text", "text": "The deploy preview 404s on every page except the home page. Can you find out why?"}]},
            {"id": "a1", "role": "assistant", "createdAt": at + 1000, "deviceId": "studio", "status": "complete",
             "parts": [{"id": "p", "kind": "text", "text": "Found it: the preview build sets `basePath` to `/site`, but the router links are absolute. I made them relative to the base path and the preview now serves every page."}]},
        ]}),
    )
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let out = std::path::PathBuf::from(args.get(1).cloned().unwrap_or("offline.png".into()));
    let mode = args.get(2).cloned().unwrap_or("chat".into());
    let light = args.iter().any(|a| a == "light");
    let temp = tempfile::tempdir()?;
    let cwd = temp.path().join("workspace");
    std::fs::create_dir_all(&cwd)?;
    // Debug builds carry large engine futures; give workers room for them.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(32 << 20)
        .build()?;
    let core = runtime.block_on(async {
        zuse_engine::EngineCore::assemble(
            &temp.path().join("engine"),
            Arc::new(zuse_engine::default_registry()),
            zuse_protocol::HarnessId::ClaudeCode,
            None,
        )
    })?;
    core.workspace.create_chat(
        "chat",
        None,
        Some(&core.device_id),
        None,
        Some(cwd.to_string_lossy().into_owned()),
    )?;
    core.workspace
        .rename_chat("chat", "Review the release notes")?;
    let ipc_port = port();
    let _ipc = runtime.block_on(zuse_engine::serve_ipc(ipc_port, core.rpc_service()))?;
    let data = temp.path().join("ui");
    std::fs::create_dir(&data)?;
    let local = EngineBootConfig {
        target: None,
        data_dir: data.clone(),
        ipc_port,
        edge_url: String::new(),
        edge_token: None,
        org_id: None,
        workos_client_id: None,
        default_harness: zuse_protocol::HarnessId::ClaudeCode,
    };
    let handle = runtime.block_on(state::EngineHandle::bootstrap(local.clone()))?;
    let mut chats = core.workspace.read_chats()?;
    let device = core.device_id.clone();
    let now = chrono::Utc::now();
    let chat = mode == "chat";
    if chat {
        for chat in &mut chats {
            chat.device_id = "studio".into();
        }
    } else {
        save_offline_computer(&data, now)?;
    }
    let session: zuse_protocol::Session = serde_json::from_value(json!({
        "chatId": "chat", "deviceId": "studio", "status": "idle",
        "startedAt": now - chrono::TimeDelta::minutes(9), "updatedAt": now,
        "backgroundTasks": [{
            "id": "watch", "kind": "shell", "description": "Watch the docs build",
            "command": "npm run docs:watch", "startedAt": now - chrono::TimeDelta::minutes(8),
            "stoppable": true,
        }],
    }))?;
    let at = now.timestamp_millis() - 600_000;
    let entries = json!([
        {"id": "u1", "role": "user", "createdAt": at, "deviceId": "studio",
         "parts": [{"id": "t", "kind": "text", "text": "Can you tighten the release notes and keep the docs build running while I look?"}]},
        {"id": "a1", "role": "assistant", "createdAt": at + 1000, "deviceId": "studio", "status": "complete",
         "parts": [{"id": "p", "kind": "text", "text": "Done: the notes now lead with the three user-facing changes, and the docs build is watching in the background."}]},
    ]);

    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx| {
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
            appearance::init(
                if light {
                    appearance::AppearanceMode::Light
                } else {
                    appearance::AppearanceMode::Dark
                },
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
                    serde_json::from_value(json!({"id": device, "name": "This device",
                    "platform": std::env::consts::OS, "lastSeenAt": now}))
                    .unwrap(),
                    // Last checked in two hours ago.
                    serde_json::from_value(json!({"id": "studio", "name": "Studio",
                    "platform": "macos", "lastSeenAt": now - chrono::TimeDelta::hours(2)}))
                    .unwrap(),
                ];
                s.chats = chats;
                if chat {
                    s.apply_sessions(vec![session]);
                    s.selected_chat = Some("chat".into());
                }
                s.auto_selected = true;
                s.chats_synced = true;
                s.spaces_synced = true;
                s.no_project = true;
                s
            });
            let boot = local;
            let window = cx
                .open_window(
                    WindowOptions {
                        window_background: theme::Theme::of(cx).window_background_appearance(),
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(40.), px(40.)),
                            size(px(1100.), px(720.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| cx.new(|cx| shell::Shell::new(state.clone(), boot, cx)),
                )
                .unwrap();
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            state.update(cx, |_, cx| cx.notify());
            cx.activate(true);
            cx.spawn(async move |cx| {
                let executor = cx.background_executor().clone();
                let pause = move |ms| executor.timer(std::time::Duration::from_millis(ms));
                pause(800).await;
                if chat {
                    state.update(cx, |s, cx| {
                        s.receive_transcript_frame(
                            zuse_doc::TranscriptFrame::Reset {
                                reset: serde_json::from_value(entries).unwrap(),
                            },
                            cx,
                        )
                        .unwrap();
                        cx.notify();
                    });
                }
                // FIXTURE_HOLD_MS keeps the window up longer for an outside capture.
                let hold = std::env::var("FIXTURE_HOLD_MS")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(3000);
                pause(hold).await;
                let status = state.read_with(cx, |s, _| format!("{:?}", s.connection));
                eprintln!("connection: {status}");
                let captured = gpui::AnyWindowHandle::from(window).update(cx, |_, w, cx| {
                    w.draw(cx).clear(cx);
                    w.present_if_needed();
                    match w.render_to_image() {
                        Ok(image) => image.save(&out).map_err(anyhow::Error::from),
                        // X11 without offscreen rendering: the screen itself.
                        Err(_) => std::process::Command::new("import")
                            .args(["-window", "root"])
                            .arg(&out)
                            .status()
                            .map(|_| ())
                            .map_err(anyhow::Error::from),
                    }
                });
                eprintln!("capture: {captured:?}");
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    runtime.block_on(core.shutdown());
    Ok(())
}
