//! New Intern page from offline data: several projects on two devices.
//! Usage: `intern-create-fixture <capture directory>`; writes `create.png`,
//! `character.png`, `machine.png`, `search.png`, `no-match.png`, `model.png`
//! and `model-picked.png`. INTERN_FIXTURE_WIDTH sets the window's width.
use gpui::{AnyWindowHandle, AppContext, AsyncApp, Bounds, WindowBounds, WindowOptions, px, size};
use std::{path::Path, time::Duration};
use zuse_ui::*;

async fn pause(cx: &mut AsyncApp) {
    cx.background_executor()
        .timer(Duration::from_millis(600))
        .await;
}

async fn capture(window: AnyWindowHandle, cx: &mut AsyncApp, path: &Path) -> anyhow::Result<()> {
    window.update(cx, |_, w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
        w.present_if_needed();
    })?;
    pause(cx).await;
    let status = std::process::Command::new("python3")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/examples/private-secrets-fixture/capture.py"
        ))
        .arg(std::process::id().to_string())
        .arg(path)
        .status()?;
    anyhow::ensure!(status.success(), "fixture window capture failed");
    Ok(())
}

/// Press and release at a point in the window, as a person would.
async fn click(window: AnyWindowHandle, cx: &mut AsyncApp, x: f32, y: f32) {
    let position = gpui::point(px(x), px(y));
    window
        .update(cx, |_, w, cx| {
            w.dispatch_event(
                gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                    position,
                    ..Default::default()
                }),
                cx,
            );
            w.dispatch_event(
                gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                    button: gpui::MouseButton::Left,
                    position,
                    click_count: 1,
                    ..Default::default()
                }),
                cx,
            );
            w.dispatch_event(
                gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                    button: gpui::MouseButton::Left,
                    position,
                    click_count: 1,
                    ..Default::default()
                }),
                cx,
            );
        })
        .unwrap();
    pause(cx).await;
}

fn main() -> anyhow::Result<()> {
    let out = std::path::PathBuf::from(
        std::env::args()
            .nth(1)
            .ok_or_else(|| anyhow::anyhow!("usage: intern-create-fixture <dir>"))?,
    );
    std::fs::create_dir_all(&out)?;
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx| {
            gpui_tokio::init(cx);
            gpui_base::init(cx);
            let mut settings = settings::UiSettings::default();
            settings.onboarding_completed = true;
            settings.experimental_interns.insert("device:local".into());
            settings.save(&data).unwrap();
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
                // INTERN_FIXTURE_LIGHT captures the light theme.
                if std::env::var_os("INTERN_FIXTURE_LIGHT").is_some() {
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
                s.connection = zuse_protocol::view::ConnectionStatus::Ready;
                s.workspace_scope = Some(zuse_protocol::WorkspaceScope::Local);
                s.local_device_id = Some("local".into());
                s.devices = serde_json::from_value(serde_json::json!([
                    {"id":"local","name":"Studio Mac","platform":"macos","lastSeenAt":null},
                    {"id":"remote","name":"Build server","platform":"linux","lastSeenAt":null}
                ]))
                .unwrap();
                s.auto_selected = true;
                s.chats_synced = true;
                s.spaces_synced = true;
                s.selected_space = Some("web".into());
                let space = |id: &str, device: &str, path: &str, remote: Option<&str>| {
                    serde_json::from_value(serde_json::json!({
                        "id": id, "deviceId": device, "path": path,
                        "remoteRepository": remote,
                        "createdAt": "2026-09-08T00:00:00Z"
                    }))
                    .unwrap()
                };
                s.spaces = vec![
                    space(
                        "web",
                        "local",
                        "/Users/sam/code/acme-web",
                        Some("github.com/acme/web"),
                    ),
                    space(
                        "api",
                        "local",
                        "/Users/sam/code/acme-api",
                        Some("github.com/acme/api"),
                    ),
                    space(
                        "docs",
                        "local",
                        "/Users/sam/code/acme-docs",
                        Some("github.com/acme/docs"),
                    ),
                    space(
                        "mobile",
                        "local",
                        "/Users/sam/code/acme-mobile",
                        Some("github.com/acme/mobile"),
                    ),
                    space("notes", "local", "/Users/sam/notes", None),
                    space(
                        "infra",
                        "remote",
                        "/srv/repos/infra",
                        Some("github.com/acme/infra"),
                    ),
                    space(
                        "billing",
                        "remote",
                        "/srv/repos/billing-worker",
                        Some("github.com/acme/billing-worker"),
                    ),
                    space("scratch", "remote", "/srv/scratch", None),
                ];
                s
            });
            let boot = EngineBootConfig {
                target: None,
                data_dir: data,
                ipc_port: 0,
                edge_url: String::new(),
                edge_token: None,
                org_id: None,
                workos_client_id: None,
                default_harness: HarnessId::ClaudeCode,
            };
            let window = cx
                .open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            gpui::point(px(12.), px(30.)),
                            size(
                                px(std::env::var("INTERN_FIXTURE_WIDTH")
                                    .ok()
                                    .and_then(|width| width.parse().ok())
                                    .unwrap_or(1100.)),
                                px(900.),
                            ),
                        ))),
                        titlebar: Some(gpui::TitlebarOptions {
                            title: None,
                            appears_transparent: true,
                            traffic_light_position: Some(gpui::point(px(14.), px(14.))),
                        }),
                        app_owns_titlebar_drag: true,
                        ..Default::default()
                    },
                    |_, cx| cx.new(|cx| shell::Shell::new(state.clone(), boot, cx)),
                )
                .unwrap();
            let handle: AnyWindowHandle = window.into();
            cx.spawn(async move |cx| {
                pause(cx).await;
                window
                    .update(cx, |shell, _, cx| shell.fixture_open_new_intern(cx))
                    .unwrap();
                pause(cx).await;
                capture(handle, cx, &out.join("create.png")).await.unwrap();
                window
                    .update(cx, |shell, _, cx| shell.fixture_scroll_intern_page(cx))
                    .unwrap();
                pause(cx).await;
                capture(handle, cx, &out.join("create-end.png"))
                    .await
                    .unwrap();
                // `x,y` points from INTERN_CLICKS, with a capture after each.
                if let Ok(points) = std::env::var("INTERN_CLICKS") {
                    for (index, point) in points.split_whitespace().enumerate() {
                        let (x, y) = point.split_once(',').expect("x,y");
                        click(handle, cx, x.parse().unwrap(), y.parse().unwrap()).await;
                        capture(handle, cx, &out.join(format!("click-{index}.png")))
                            .await
                            .unwrap();
                    }
                }
                for (character, file) in [(true, "character.png"), (false, "machine.png")] {
                    window
                        .update(cx, |shell, _, cx| {
                            shell.fixture_open_intern_choices(character, cx)
                        })
                        .unwrap();
                    pause(cx).await;
                    capture(handle, cx, &out.join(file)).await.unwrap();
                }
                for (query, file) in [("acme", "search.png"), ("zzz", "no-match.png")] {
                    let searched = window
                        .update(cx, |shell, _, cx| {
                            shell.fixture_search_repositories(query, cx)
                        })
                        .unwrap();
                    if !searched {
                        break;
                    }
                    pause(cx).await;
                    window
                        .update(cx, |shell, _, cx| shell.fixture_scroll_intern_page(cx))
                        .unwrap();
                    pause(cx).await;
                    capture(handle, cx, &out.join(file)).await.unwrap();
                }
                // The Model field's menu, and the field after a pick from it.
                for (pick, file) in [(false, "model.png"), (true, "model-picked.png")] {
                    window
                        .update(cx, |shell, window, cx| {
                            let picker = shell.fixture_intern_model_picker().unwrap();
                            picker.update(cx, |picker, cx| {
                                if pick {
                                    picker.fixture_pick_highlighted(cx);
                                    picker.fixture_close_model_menu(cx);
                                } else {
                                    picker.fixture_compact_catalog(cx);
                                    picker.open_model_menu(window, cx);
                                }
                            });
                        })
                        .unwrap();
                    pause(cx).await;
                    capture(handle, cx, &out.join(file)).await.unwrap();
                }
                window.update(cx, |_, w, _| w.blur()).unwrap();
                pause(cx).await;
                window.update(cx, |_, w, _| w.remove_window()).unwrap();
                pause(cx).await;
                cx.update(|cx| cx.quit());
            })
            .detach();
            state.update(cx, |_, cx| cx.notify());
            cx.activate(true);
        });
    Ok(())
}
