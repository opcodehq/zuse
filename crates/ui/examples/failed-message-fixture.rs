//! A cloud chat message its computer refused, for screenshots of how it
//! reads: back in the draft with its files, the files over the limit
//! outlined, a tray on the composer saying why (Discard, Split into 2), and
//! a faint note in the chat.
//!
//! Usage: `failed-message-fixture <out.png> [dark|light] [one]` — `one`
//! shows a refusal for another reason (why and Discard only). Captures once
//! and exits. No agent runs.
use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};
use image::{ImageEncoder, Rgba, RgbaImage};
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

/// A small screenshot-like PNG: a window with a sidebar and a few rows.
/// `pad` bytes after its end make it weigh what a full-size screenshot does.
fn screenshot(seed: u8, pad: usize) -> Vec<u8> {
    let (w, h) = (320u32, 200u32);
    let image = RgbaImage::from_fn(w, h, |x, y| {
        let bg = [24u8.wrapping_add(seed / 8), 26, 32];
        if x < 70 {
            Rgba([36, 38, 46, 255])
        } else if y < 22 {
            Rgba([44, 46, 56, 255])
        } else if (y / 24) % 2 == 0 && x > 90 && x < 90 + (seed as u32 % 120 + 100) {
            Rgba([90 + seed / 3, 140, 200 - seed / 4, 255])
        } else {
            Rgba([bg[0], bg[1], bg[2], 255])
        }
    });
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(image.as_raw(), w, h, image::ExtendedColorType::Rgba8)
        .unwrap();
    png.resize(png.len() + pad, 0);
    png
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let out = std::path::PathBuf::from(args.get(1).cloned().unwrap_or("failed-message.png".into()));
    let light = args.iter().any(|a| a == "light");
    let no_files = args.iter().any(|a| a == "one");
    let temp = tempfile::tempdir()?;
    let cwd = temp.path().join("workspace");
    std::fs::create_dir_all(&cwd)?;
    let runtime = tokio::runtime::Runtime::new()?;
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
    core.workspace.rename_chat("chat", "Onboarding review")?;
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
    let chats = core.workspace.read_chats()?;
    let device = core.device_id.clone();
    let at = 1788900000000_i64;
    let entries = json!([
        {"id": "u1", "role": "user", "createdAt": at, "deviceId": device,
         "parts": [{"id": "t", "kind": "text", "text": "Can you tighten the onboarding copy on the welcome screen?"}]},
        {"id": "a1", "role": "assistant", "createdAt": at + 1000, "deviceId": device, "status": "complete",
         "parts": [{"id": "p", "kind": "text", "text": "Done: the welcome screen now reads in two short lines, and the button says **Get started**. Send screenshots if anything still feels long."}]},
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
                    "platform": std::env::consts::OS, "lastSeenAt": null}))
                    .unwrap(),
                ];
                s.chats = chats;
                s.selected_chat = Some("chat".into());
                s.auto_selected = true;
                s.chats_synced = true;
                s.spaces_synced = true;
                s.no_project = true;
                s
            });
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
                pause(800).await;
                let (transcript, composer) = window
                    .update(cx, |shell, _, cx| {
                        (
                            shell.fixture_transcript(),
                            shell.fixture_appshots_composer(cx),
                        )
                    })
                    .unwrap();
                transcript.update(cx, |t, cx| t.fixture_refused_note(cx));
                let text =
                    "you see how good these onboarding is? make the rest of the screens match";
                // Eight full-size screenshots, about 34 MB, refused by a
                // computer that takes 20 MB in one message; or the same
                // message refused because its model went away.
                let code = if no_files {
                    "cloud_command_model_changed"
                } else {
                    "cloud_command_assets_too_large"
                };
                let files = (0..8u8)
                    .map(|i| {
                        attachments::stage_png_bytes(
                            format!("Image #{}.png", i + 1),
                            screenshot(i * 29, 4_400_000),
                        )
                    })
                    .collect();
                composer.update(cx, |c, cx| c.fixture_cloud_refused(code, text, files, cx));
                // FIXTURE_HOLD_MS keeps the window up longer for an outside capture.
                let hold = std::env::var("FIXTURE_HOLD_MS")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(2500);
                pause(hold).await;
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
