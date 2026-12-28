//! Written commit messages and pull request text in the real window, over a
//! real engine and Git repository. A scripted agent stands in for the model.
//!
//! Usage: `git-writing-fixture [dark|light] [settings] [error]`. Stays open
//! for `FIXTURE_HOLD_MS` so an outside script can click and take pictures.
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use futures::stream::BoxStream;
use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};
use serde_json::json;
use zuse_protocol::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SteeringMode,
};
use zuse_providers::{Harness, HarnessError, RunControls};
use zuse_rpc::methods;
use zuse_ui::*;

struct Agent {
    fails: bool,
}

#[async_trait::async_trait]
impl Harness for Agent {
    fn id(&self) -> HarnessId {
        HarnessId::Codex
    }
    fn display_name(&self) -> &str {
        "Codex"
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::StepBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[ReasoningLevel::Minimal]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(Vec::new())
    }
    async fn run(
        &self,
        _request: RunRequest,
        _controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        Err(HarnessError::Protocol("only writes text".into()))
    }
    async fn run_isolated(
        &self,
        request: RunRequest,
        _controls: RunControls,
        instructions: &'static str,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        println!("--- asked\n{}\n---", request.prompt);
        let text = if instructions.contains("commit message") {
            json!({
                "title": "Keep drafts when the connection drops",
                "body": "Drafts were only saved after a sync, so closing the app offline lost them.",
            })
        } else {
            json!({
                "title": "Keep drafts offline",
                "body": "## What\nDrafts are saved before they sync, so closing the app without a connection no longer loses them.\n\n## Check\n- [ ] Close the app while offline",
            })
        };
        let error = self.fails.then(|| "usage limit reached".to_owned());
        let wait = Duration::from_millis(if self.fails { 100 } else { 3_000 });
        let events = [
            AgentEvent::TextDelta {
                text: text.to_string(),
            },
            AgentEvent::Done {
                status: if self.fails {
                    DoneStatus::Errored
                } else {
                    DoneStatus::Completed
                },
                result: None,
                error,
                session_id: None,
            },
        ];
        Ok(futures::stream::once(tokio::time::sleep(wait))
            .flat_map(move |()| futures::stream::iter(events.clone().map(Ok)))
            .boxed())
    }
}

fn git(root: &Path, args: &[&str]) {
    let done = std::process::Command::new("git")
        .args(["-c", "commit.gpgsign=false"])
        .args([
            "-c",
            "user.name=Sample",
            "-c",
            "user.email=sample@localhost",
        ])
        .args(args)
        .current_dir(root)
        .status()
        .unwrap();
    assert!(done.success(), "git {args:?}");
}

/// A branch two commits ahead of `main`, with staged and unstaged changes.
fn repository(root: &Path) {
    let write = |path: &str, text: &str| {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    git(root, &["init", "-q", "-b", "main"]);
    write("src/store.ts", "export const save = sync;\n");
    write("README.md", "# Fieldnotes\n");
    write(".github/pull_request_template.md", "## What\n\n## Check\n");
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "Start the notes store"]);
    git(root, &["switch", "-qc", "offline-drafts"]);
    write(
        "src/disk.ts",
        "export const write = (draft) => disk.put(draft);\n",
    );
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", "Add a place on disk for drafts"]);
    write(
        "src/store.ts",
        "export const save = async (draft) => {\n  await write(draft);\n  await sync(draft);\n};\n",
    );
    write(".env", "NOTES_TOKEN=sample\n");
    git(root, &["add", "-A"]);
    write("README.md", "# Fieldnotes\n\nWorks offline.\n");
}

fn port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn main() -> anyhow::Result<()> {
    let has = |word: &str| std::env::args().any(|arg| arg == word);
    let (light, in_settings) = (has("light"), has("settings"));
    let temp = tempfile::tempdir()?;
    let cwd = temp.path().join("fieldnotes");
    std::fs::create_dir_all(&cwd)?;
    repository(&cwd);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(zuse_engine::RUNTIME_STACK_SIZE)
        .build()?;
    let registry = zuse_engine::HarnessRegistry::new();
    registry.register(Arc::new(Agent {
        fails: has("error"),
    }));
    let core = runtime.block_on(async {
        let core = zuse_engine::EngineCore::assemble(
            &temp.path().join("engine"),
            Arc::new(registry),
            HarnessId::Codex,
            None,
        )?;
        let client = zuse_rpc::memory_client(core.rpc_service());
        for change in [
            json!({"op": "createSpace", "spaceId": "space", "deviceId": core.device_id, "path": cwd, "name": "fieldnotes", "gitDetected": true}),
            json!({"op": "createChat", "chatId": "chat", "spaceId": "space", "cwd": cwd}),
        ] {
            client.call(methods::MUTATE, change).await?;
        }
        core.workspace.rename_chat("chat", "Keep drafts offline")?;
        anyhow::Ok(core)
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
        default_harness: HarnessId::Codex,
    };
    let handle = runtime.block_on(state::EngineHandle::bootstrap(boot.clone()))?;
    let (chats, spaces) = (core.workspace.read_chats()?, core.workspace.read_spaces()?);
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
                s.spaces = spaces;
                s.selected_chat = Some("chat".into());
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
                            gpui::point(px(0.), px(0.)),
                            size(px(1400.), px(900.)),
                        ))),
                        ..Default::default()
                    },
                    |_, cx| cx.new(|cx| shell::Shell::new(state.clone(), boot, cx)),
                )
                .unwrap();
            cx.activate(true);
            cx.spawn(async move |cx| {
                let executor = cx.background_executor().clone();
                let pause = |ms| executor.timer(Duration::from_millis(ms));
                pause(800).await;
                window
                    .update(cx, |shell, window, cx| {
                        if in_settings {
                            shell.fixture_pull_request_settings(true, cx);
                        } else {
                            shell.fixture_open_review(window, cx);
                        }
                    })
                    .unwrap();
                let hold = std::env::var("FIXTURE_HOLD_MS")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(2_500);
                // X11 without a window manager presents only what is asked for.
                for _ in 0..hold / 100 {
                    pause(100).await;
                    let _ = gpui::AnyWindowHandle::from(window).update(cx, |_, window, cx| {
                        window.draw(cx).clear();
                        window.present_if_needed();
                    });
                }
                // Past the toolkit's leak check, which a whole window never meets.
                drop(temp);
                std::process::exit(0);
            })
            .detach();
        });
    Ok(())
}
