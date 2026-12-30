//! Plan review evidence: a plan-mode chat whose last turn ended with a plan,
//! captured with the Approve / Keep planning step in the composer's place.
use gpui::{AppContext, AsyncApp, Bounds, WindowBounds, WindowOptions, px, size};
use std::{path::PathBuf, sync::Arc, time::Duration};
use zuse_protocol::HarnessId;
use zuse_ui::*;
const CHAT: &str = "plan-demo";
const PLAN: &str = "## Plan\n\n1. Read the finished plan-mode turn off the transcript.\n2. Show **Approve** and **Keep planning** in place of the composer.\n3. Approve turns plan mode off and asks the agent to implement the plan.\n\nThis is the implementation plan; no source changes or tests have run in the read-only workspace.";

async fn pause(cx: &mut AsyncApp, ms: u64) {
    cx.background_executor()
        .timer(Duration::from_millis(ms))
        .await;
}

async fn capture(
    window: gpui::AnyWindowHandle,
    cx: &mut AsyncApp,
    path: PathBuf,
) -> anyhow::Result<()> {
    window.update(cx, |_, window, cx| {
        window.refresh();
        let arena = window.draw(cx);
        window.present_if_needed();
        arena.clear(cx);
    })?;
    pause(cx, 120).await;
    let status = std::process::Command::new("python3")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/examples/private-secrets-fixture/capture.py"
        ))
        .arg(std::process::id().to_string())
        .arg(path)
        .status()?;
    anyhow::ensure!(status.success(), "native window capture failed");
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let output = PathBuf::from(std::env::args().nth(1).expect("output directory"));
    std::fs::create_dir_all(&output)?;
    let temp = tempfile::tempdir()?;
    let directory = temp.path().join("zuse");
    std::fs::create_dir(&directory)?;
    let cwd = directory.canonicalize()?.to_string_lossy().into_owned();
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    let registry = Arc::new(zuse_engine::HarnessRegistry::new());
    let core = zuse_engine::EngineCore::assemble(
        &temp.path().join("engine"),
        registry,
        HarnessId::Codex,
        None,
    )?;
    core.workspace
        .create_space("zuse", &core.device_id, &cwd, Some("zuse".into()), true)?;
    let config = serde_json::from_value(
        serde_json::json!({"harness":"codex","model":"gpt-5.6-sol","sandbox":"auto","plan":true}),
    )?;
    core.workspace.create_chat(
        CHAT,
        Some("zuse"),
        Some(&core.device_id),
        Some(config),
        Some(cwd.clone()),
    )?;
    core.workspace.rename_chat(CHAT, "Plan mode approval")?;
    core.doc_host.open(CHAT)?;
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    drop(listener);
    let _ipc = runtime.block_on(zuse_engine::serve_ipc(port, core.rpc_service()))?;
    let data = temp.path().join("ui");
    std::fs::create_dir(&data)?;
    let boot = EngineBootConfig {
        target: None,
        data_dir: data.clone(),
        ipc_port: port,
        edge_url: String::new(),
        edge_token: None,
        org_id: None,
        workos_client_id: None,
        default_harness: HarnessId::Codex,
    };
    let handle = runtime.block_on(state::EngineHandle::bootstrap(boot.clone()))?;
    let chats = core.workspace.read_chats()?;
    let spaces = core.workspace.read_spaces()?;
    let device = core.device_id.clone();
    let at = chrono::Utc::now().timestamp_millis();
    let transcript = serde_json::json!([
        {"id":"ask","role":"user","parts":[{"kind":"text","id":"ask-text","text":"Plan mode is not working correctly. Find out why there is no way to approve the plan."}],"createdAt":at,"deviceId":device},
        {"id":"plan","role":"assistant","parts":[{"kind":"text","id":"plan-text","text":PLAN}],"createdAt":at+1,"deviceId":device,"status":"complete","durationMs":254000}
    ]);
    let failure = Arc::new(std::sync::Mutex::new(None));
    let result = failure.clone();
    gpui_platform::application().with_assets(icons::Assets).run(move |cx| {
        gpui_tokio::init(cx);
        gpui_base::init(cx);
        let mut prefs = settings::UiSettings::default();
        prefs.github_star_banner_dismissed = true;
        settings::init(prefs.clone(), data.clone(), cx);
        let fonts = typography::register_fonts(cx);
        typography::init(prefs.ui_font_family.clone(), prefs.ui_font_size, prefs.terminal_font_family.clone(), prefs.terminal_font_size, prefs.code_font_family.clone(), prefs.code_font_size, fonts, cx);
        theme_library::init(data.clone(), cx);
        appearance::init(appearance::AppearanceMode::Dark, prefs.theme_selection, prefs.accent, prefs.surface, cx);
        composer::init(cx, prefs.composer_send_behavior);
        history::init(prefs.git_history_columns, prefs.git_history_column_widths, prefs.git_history_column_order, prefs.git_history_author_display, cx);
        terminal::panel::init(cx);
        app_menus::init(cx);
        let state = cx.new(|_| {
            let mut state = state::AppState::new();
            state.fixture_attachment_engine(handle);
            state.connection = zuse_protocol::view::ConnectionStatus::Ready;
            state.workspace_scope = Some(zuse_protocol::WorkspaceScope::Development);
            state.auth = Some(zuse_protocol::AuthState::SignedOut);
            state.apply_cloud_account(serde_json::json!({"user":null,"login":null}));
            state.local_device_id = Some(device.clone());
            state.chats = chats;
            state.spaces = spaces;
            state.selected_space = Some("zuse".into());
            state.devices = vec![serde_json::from_value(serde_json::json!({"id":device,"name":"This device","platform":"linux","lastSeenAt":null})).unwrap()];
            state.auto_selected = true;
            state.chats_synced = true;
            state.spaces_synced = true;
            state.selected_chat = Some(CHAT.into());
            state
        });
        let window = cx.open_window(WindowOptions { window_background: theme::Theme::of(cx).window_background_appearance(), window_bounds: Some(WindowBounds::Windowed(Bounds::new(gpui::point(px(0.), px(0.)), size(px(1200.), px(820.))))), ..Default::default() }, |_, cx| cx.new(|cx| shell::Shell::new(state.clone(), boot, cx))).unwrap();
        let composer = window.update(cx, |shell, _, cx| shell.fixture_appshots_composer(cx)).unwrap();
        state.update(cx, |_, cx| cx.notify());
        cx.activate(true);
        cx.spawn(async move |cx| {
            let run: anyhow::Result<()> = async {
                pause(cx, 1000).await;
                state.update(cx, |state, cx| {
                    state.receive_transcript_frame(zuse_doc::TranscriptFrame::Reset { reset: serde_json::from_value(transcript).unwrap() }, cx).unwrap();
                    cx.notify();
                });
                let mut shown = false;
                for _ in 0..50 {
                    shown = composer.update(cx, |composer, cx| composer.fixture_plan_review_shown(cx));
                    if shown {
                        break;
                    }
                    pause(cx, 100).await;
                }
                anyhow::ensure!(shown, "the plan review did not replace the composer");
                pause(cx, 700).await;
                capture(window.into(), cx, output.join("plan-approval.png")).await?;
                cx.update(|cx| appearance::set_mode(appearance::AppearanceMode::Light, cx));
                pause(cx, 700).await;
                capture(window.into(), cx, output.join("plan-approval-light.png")).await?;
                Ok(())
            }
            .await;
            if let Err(error) = run {
                eprintln!("Plan review capture failed: {error:#}");
                *result.lock().unwrap() = Some(format!("{error:#}"));
            }
            drop(composer);
            drop(state);
            let _ = gpui::AnyWindowHandle::from(window).update(cx, |_, window, cx| {
                window.disable_focus();
                window.draw(cx).clear(cx);
                window.remove_window();
            });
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
