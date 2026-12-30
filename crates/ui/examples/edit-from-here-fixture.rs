//! "Edit from here" on a real engine: a scripted agent changes a sample
//! project in its own Git worktree, and the window is driven from stdin.
//!
//! Usage: `edit-from-here-fixture`, then one command per line:
//! `click <x> <y>`, `move <x> <y>`, `scroll <pixels>`, `key <keystroke>`, `theme light|dark`,
//! `share` (a second chat opens in the worktree), `block` (going back fails),
//! `capture <file.png>`, `wait <ms>` and `quit`. No live agent runs.
use anyhow::Context as _;
use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use gpui::{
    AnyWindowHandle, AppContext, AsyncApp, Bounds, PlatformInput, WindowBounds, WindowOptions, px,
    size,
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use zuse_protocol::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SteeringMode,
};
use zuse_providers::{Harness, HarnessError, RunControls, SessionCut};
use zuse_ui::*;

const CHAT: &str = "cart";
const MODEL: &str = "claude-opus-5-6";
const ASKED: [&str; 3] = [
    "The cart total is wrong when a discount code is used. Can you find out why?",
    "Change the order, and follow cart-notes.md for the rounding.",
    "Now the same for the receipt email.",
];

/// Answers the sample messages. Copying its session takes a moment, so the
/// time in between can be captured too.
struct SampleAgent;

#[async_trait]
impl Harness for SampleAgent {
    fn id(&self) -> HarnessId {
        HarnessId::ClaudeCode
    }
    fn display_name(&self) -> &str {
        "Claude"
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::TurnBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![Model {
            id: MODEL.into(),
            label: "Opus 5.6".into(),
            description: None,
            reasoning_levels: Vec::new(),
            options: Vec::new(),
            unlimited: false,
        }])
    }
    async fn fork_session_before(&self, cut: &SessionCut) -> Result<Option<String>, HarnessError> {
        tokio::time::sleep(Duration::from_secs(2)).await;
        Ok(Some(format!("{} copy", cut.session_id)))
    }
    async fn run(
        &self,
        request: RunRequest,
        _: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let asked = ASKED
            .iter()
            .position(|asked| request.prompt.contains(&asked[..20]));
        let (answer, files): (&str, &[&str]) = match asked {
            Some(0) => (
                "The total adds the shipping cost before it takes the discount off, so the code also discounts shipping.\n\nI can change the order in `cart/total.ts`, or keep it and show the discount per line.",
                &[],
            ),
            Some(1) => (
                "Done. The discount now comes off before shipping is added, and each line rounds to the nearest cent.",
                &["cart/total.ts", "cart/total.test.ts", "cart/round.ts"],
            ),
            _ => (
                "The receipt email uses the same total now. I also added two tests.",
                &["emails/receipt.tsx", "emails/receipt.test.tsx"],
            ),
        };
        for file in files {
            let file = Path::new(&request.cwd).join(file);
            std::fs::create_dir_all(file.parent().unwrap_or(&file))
                .and_then(|()| std::fs::write(&file, answer))?;
        }
        let session = request.resume.unwrap_or_else(|| "sample".into());
        let events = [
            AgentEvent::SessionStarted {
                harness: HarnessId::ClaudeCode,
                model: MODEL.into(),
                tools: Vec::new(),
                cwd: request.cwd,
                session_id: session.clone(),
                assistant_message_id: String::new(),
            },
            AgentEvent::TextDelta {
                text: answer.into(),
            },
            AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: Some(session),
            },
        ];
        Ok(futures::stream::iter(events.map(Ok)).boxed())
    }
}

fn git(folder: &Path, args: &[&str]) -> anyhow::Result<()> {
    let status = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=Sample",
            "-c",
            "user.email=sample@example.com",
        ])
        .args(args)
        .current_dir(folder)
        .status()?;
    anyhow::ensure!(status.success(), "git {args:?} failed");
    Ok(())
}

/// Send the sample messages one after the other, the second with a file.
async fn converse(core: &zuse_engine::EngineCore, cwd: &str, notes: &str) -> anyhow::Result<()> {
    for (at, asked) in ASKED.iter().enumerate() {
        let files = if at == 1 {
            vec![notes.to_owned()]
        } else {
            Vec::new()
        };
        let request: RunRequest = serde_json::from_value(serde_json::json!({
            "cwd": cwd,
            "sandbox": "workspace-write",
            "prompt": attachments::with_attachments(asked, &files),
        }))?;
        let id = Some(format!("asked-{at}"));
        core.sessions
            .dispatch(CHAT, HarnessId::ClaudeCode, request, id)
            .await?;
        let replies = || -> anyhow::Result<usize> {
            let entries = core.doc_host.open(CHAT)?.doc().read_entries()?;
            let done = |entry: &&zuse_doc::SessionMessageEntry| {
                entry.status == Some(zuse_doc::MessageStatus::Complete)
            };
            Ok(entries.iter().filter(done).count())
        };
        tokio::time::timeout(Duration::from_secs(30), async {
            while core.sessions.has_run(CHAT) || replies()? <= at {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            anyhow::Ok(())
        })
        .await
        .context("the sample agent did not finish")??;
    }
    Ok(())
}

async fn pause(cx: &mut AsyncApp, ms: u64) {
    let timer = cx.background_executor().timer(Duration::from_millis(ms));
    timer.await;
}

fn dispatch(
    window: AnyWindowHandle,
    cx: &mut AsyncApp,
    event: PlatformInput,
) -> anyhow::Result<()> {
    window.update(cx, |_, window, cx| {
        window.dispatch_event(event, cx);
    })
}

/// Move the pointer to a point in the window, and click there if asked.
fn point_at(
    window: AnyWindowHandle,
    cx: &mut AsyncApp,
    at: &str,
    click: bool,
) -> anyhow::Result<()> {
    let (x, y) = at.split_once(' ').context("expected <x> <y>")?;
    let position = gpui::point(px(x.parse()?), px(y.parse()?));
    let moved = gpui::MouseMoveEvent {
        position,
        ..Default::default()
    };
    dispatch(window, cx, PlatformInput::MouseMove(moved))?;
    if click {
        let down = gpui::MouseDownEvent {
            position,
            click_count: 1,
            ..Default::default()
        };
        let up = gpui::MouseUpEvent {
            position,
            click_count: 1,
            ..Default::default()
        };
        dispatch(window, cx, PlatformInput::MouseDown(down))?;
        dispatch(window, cx, PlatformInput::MouseUp(up))?;
    }
    Ok(())
}

/// Turn the wheel over the middle of the chat; positive shows earlier messages.
fn scroll(window: AnyWindowHandle, cx: &mut AsyncApp, by: &str) -> anyhow::Result<()> {
    let wheel = gpui::ScrollWheelEvent {
        position: gpui::point(px(700.), px(400.)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(by.parse()?))),
        ..Default::default()
    };
    dispatch(window, cx, PlatformInput::ScrollWheel(wheel))
}

fn press(window: AnyWindowHandle, cx: &mut AsyncApp, key: &str) -> anyhow::Result<()> {
    let keystroke = gpui::Keystroke::parse(key)?;
    let down = gpui::KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    };
    dispatch(window, cx, PlatformInput::KeyDown(down))?;
    let up = gpui::KeyUpEvent { keystroke };
    dispatch(window, cx, PlatformInput::KeyUp(up))
}

fn draw(window: AnyWindowHandle, cx: &mut AsyncApp) -> anyhow::Result<()> {
    window.update(cx, |_, window, cx| {
        window.refresh();
        let arena = window.draw(cx);
        window.present_if_needed();
        arena.clear();
    })
}

fn main() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let project = temp.path().join("storefront");
    for (file, text) in [
        ("cart/total.ts", "// total\n"),
        ("emails/receipt.tsx", "// receipt\n"),
    ] {
        let file = project.join(file);
        std::fs::create_dir_all(file.parent().context("a folder")?)?;
        std::fs::write(file, text)?;
    }
    git(&project, &["init", "-qb", "main"])?;
    git(&project, &["add", "."])?;
    git(&project, &["commit", "-qm", "Sample shop"])?;
    let worktree = temp.path().join("fix-cart-total");
    let cwd = worktree.to_string_lossy().into_owned();
    git(
        &project,
        &["worktree", "add", "-qb", "fix-cart-total", &cwd],
    )?;
    let project = project.to_string_lossy().into_owned();

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(zuse_engine::RUNTIME_STACK_SIZE)
        .build()?;
    let _guard = runtime.enter();
    let registry = zuse_engine::HarnessRegistry::new();
    registry.register(Arc::new(SampleAgent));
    let engine = temp.path().join("engine");
    let harness = HarnessId::ClaudeCode;
    let core = zuse_engine::EngineCore::assemble(&engine, Arc::new(registry), harness, None)?;
    core.workspace.create_space(
        "storefront",
        &core.device_id,
        &project,
        Some("storefront".into()),
        true,
    )?;
    let add_chat = {
        let (workspace, device) = (core.workspace.clone(), core.device_id.clone());
        let config: zuse_protocol::ChatConfig = serde_json::from_value(serde_json::json!({
            "harness": "claude-code", "model": MODEL, "sandbox": "workspace-write"
        }))?;
        move |id: &str, title: &str| {
            let cwd = Some(cwd.clone());
            workspace.create_chat(
                id,
                Some("storefront"),
                Some(&device),
                Some(config.clone()),
                cwd,
            )?;
            workspace.rename_chat(id, title)
        }
    };
    add_chat(CHAT, "Fix the cart total")?;
    // "Round each line, not the total."
    let notes = "Um91bmQgZWFjaCBsaW5lLCBub3QgdGhlIHRvdGFsLg==";
    core.uploads.append("sample", notes, Some(0))?;
    let notes = core.uploads.commit("sample", "cart-notes.md")?;
    runtime.block_on(converse(&core, &worktree.to_string_lossy(), &notes))?;

    let port = std::net::TcpListener::bind("127.0.0.1:0")?
        .local_addr()?
        .port();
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
        default_harness: harness,
    };
    let handle = runtime.block_on(state::EngineHandle::bootstrap(boot.clone()))?;
    let (chats, spaces) = (core.workspace.read_chats()?, core.workspace.read_spaces()?);
    let device = core.device_id.clone();

    let (sender, mut commands) = tokio::sync::mpsc::unbounded_channel::<String>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
    });

    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx| {
            gpui_tokio::init(cx);
            gpui_base::init(cx);
            let mut prefs = settings::UiSettings::default();
            prefs.github_star_banner_dismissed = true;
            settings::init(prefs.clone(), data.clone(), cx);
            let fonts = typography::register_fonts(cx);
            typography::init(
                prefs.ui_font_family.clone(),
                prefs.ui_font_size,
                prefs.terminal_font_family.clone(),
                prefs.terminal_font_size,
                prefs.code_font_family.clone(),
                prefs.code_font_size,
                fonts,
                cx,
            );
            theme_library::init(data, cx);
            let dark = appearance::AppearanceMode::Dark;
            appearance::init(dark, prefs.theme_selection, prefs.accent, prefs.surface, cx);
            composer::init(cx, prefs.composer_send_behavior);
            history::init(
                prefs.git_history_columns,
                prefs.git_history_column_widths,
                prefs.git_history_column_order,
                prefs.git_history_author_display,
                cx,
            );
            terminal::panel::init(cx);
            app_menus::init(cx);
            let state = cx.new(|_| {
                let mut state = state::AppState::new();
                state.fixture_attachment_engine(handle);
                state.connection = zuse_protocol::view::ConnectionStatus::Ready;
                state.workspace_scope = Some(zuse_protocol::WorkspaceScope::Development);
                state.auth = Some(zuse_protocol::AuthState::SignedOut);
                state.apply_cloud_account(serde_json::json!({"user": null, "login": null}));
                state.local_device_id = Some(device.clone());
                state.devices = serde_json::from_value(serde_json::json!([
                    {"id": device, "name": "This device", "platform": "linux", "lastSeenAt": null}
                ]))
                .expect("a device");
                state.chats = chats;
                state.spaces = spaces;
                state.selected_space = Some("storefront".into());
                state.auto_selected = true;
                state.chats_synced = true;
                state.spaces_synced = true;
                state
            });
            let bounds = Bounds::new(gpui::point(px(0.), px(0.)), size(px(1200.), px(820.)));
            let options = WindowOptions {
                window_background: theme::Theme::of(cx).window_background_appearance(),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            };
            let window = cx
                .open_window(options, |_, cx| {
                    cx.new(|cx| shell::Shell::new(state.clone(), boot, cx))
                })
                .expect("a window");
            let window = AnyWindowHandle::from(window);
            state.update(cx, |state, cx| state.select_chat(Some(CHAT.into()), cx));
            cx.activate(true);
            cx.spawn(async move |cx| {
                pause(cx, 1500).await;
                while let Some(line) = commands.recv().await {
                    let (command, rest) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
                    let done = match command {
                        "click" => point_at(window, cx, rest, true),
                        "move" => point_at(window, cx, rest, false),
                        "key" => press(window, cx, rest),
                        "theme" => {
                            let mode = match rest {
                                "light" => appearance::AppearanceMode::Light,
                                _ => dark,
                            };
                            cx.update(|cx| appearance::set_mode(mode, cx));
                            Ok(())
                        }
                        "share" => add_chat("other", "Review the cart")
                            .map(|_| ())
                            .map_err(Into::into),
                        // A file where the folder for Undo belongs.
                        "block" => {
                            let folder = engine.join("rewinds");
                            let _ = std::fs::remove_dir_all(&folder);
                            std::fs::write(folder, "").map_err(Into::into)
                        }
                        "scroll" => scroll(window, cx, rest),
                        "wait" => {
                            pause(cx, rest.parse().unwrap_or(0)).await;
                            Ok(())
                        }
                        "capture" => {
                            let drawn = draw(window, cx);
                            pause(cx, 120).await;
                            drawn.and_then(|()| {
                                let script = concat!(
                                    env!("CARGO_MANIFEST_DIR"),
                                    "/examples/private-secrets-fixture/capture.py"
                                );
                                let status = std::process::Command::new("python3")
                                    .arg(script)
                                    .arg(std::process::id().to_string())
                                    .arg(PathBuf::from(rest))
                                    .status()?;
                                anyhow::ensure!(status.success(), "capture failed");
                                Ok(())
                            })
                        }
                        "quit" => break,
                        _ => Err(anyhow::anyhow!("unknown command")),
                    };
                    match done {
                        Ok(()) => println!("ok {line}"),
                        Err(error) => println!("failed {line}: {error:#}"),
                    }
                    let _ = draw(window, cx);
                    pause(cx, 50).await;
                }
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    runtime.block_on(core.shutdown());
    Ok(())
}
