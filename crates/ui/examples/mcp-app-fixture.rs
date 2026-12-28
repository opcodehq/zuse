//! A chat whose agent uses an MCP server that brings its own view, in the real
//! shell over a real engine with temporary data. Close the window to exit.
//!
//!   CLAUDE_CODE_EXECUTABLE=<agent> cargo run -p zuse-ui \
//!     --example mcp-app-fixture --features appshots-fixture -- \
//!     [--light] [message ...]
//!
//! `<agent>` starts apps/web-solid/e2e/fixtures/mcp-agent.mjs with a page and
//! a log file, as e2e/mcp-app.mjs does. Each message is one turn.
use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};
use serde_json::json;
use std::sync::Arc;
use zuse_ui::*;

const CHAT: &str = "mcp-app";

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let mut messages: Vec<String> = std::env::args().skip(1).collect();
    let light = messages.iter().any(|arg| arg == "--light");
    messages.retain(|arg| arg != "--light");
    if messages.is_empty() {
        messages.push("Show my board".into());
    }
    let temp = tempfile::tempdir()?;
    let workspace = temp.path().join("workspace");
    std::fs::create_dir(&workspace)?;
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
        CHAT,
        None,
        Some(&core.device_id),
        None,
        Some(workspace.to_string_lossy().into_owned()),
    )?;
    core.workspace.rename_chat(CHAT, "Plan the week")?;
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let ipc_port = listener.local_addr()?.port();
    drop(listener);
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
            composer::init(cx, settings.composer_send_behavior);
            terminal::panel::init(cx);
            app_menus::init(cx);
            let engine = handle.clone();
            let state = cx.new(|_| {
                let mut state = state::AppState::new();
                state.fixture_attachment_engine(handle);
                state.connection = zuse_protocol::view::ConnectionStatus::Ready;
                state.workspace_scope = Some(zuse_protocol::WorkspaceScope::Development);
                state.local_device_id = Some(device.clone());
                state.devices = vec![
                    serde_json::from_value(json!({"id": device, "name": "This device",
                        "platform": std::env::consts::OS, "lastSeenAt": null}))
                    .unwrap(),
                ];
                state.chats = chats;
                state.selected_chat = Some(CHAT.into());
                state.auto_selected = true;
                state.chats_synced = true;
                state.spaces_synced = true;
                state.no_project = true;
                state
            });
            cx.open_window(
                WindowOptions {
                    window_background: theme::Theme::of(cx).window_background_appearance(),
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        gpui::point(px(0.), px(0.)),
                        size(px(1200.), px(860.)),
                    ))),
                    ..Default::default()
                },
                |_, cx| cx.new(|cx| shell::Shell::new(state.clone(), boot, cx)),
            )
            .unwrap();
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            cx.activate(true);
            cx.spawn(async move |cx| {
                let client = engine.client();
                use zuse_rpc::methods::{QUEUE_MESSAGE, WATCH_DOC_MESSAGES};
                for text in messages {
                    let message = json!({ "chatId": CHAT, "text": text });
                    client.call(QUEUE_MESSAGE, message).await.unwrap();
                }
                let chat = json!({ "chatId": CHAT });
                let mut frames = client.subscribe(WATCH_DOC_MESSAGES, chat).await.unwrap();
                while let Some(frame) = frames.recv().await {
                    let frame = serde_json::from_value(frame).unwrap();
                    state.update(cx, |state, cx| {
                        state.receive_transcript_frame(frame, cx).unwrap();
                        cx.notify();
                    });
                }
            })
            .detach();
        });
    runtime.block_on(core.shutdown());
    Ok(())
}
