//! zuse-ui — the gpui viewport. Shell, sidebar, conversation, composer, terminal,
//! diff pane.
//!
//! Design: ARCHITECTURE.md §4; animation catalog docs/research/feature-inventory.md
//! §1.12; virtualization/markdown techniques docs/research/mugen-pretext.md.
//!
//! M3a foundation:
//! - [`theme`] — always-dark monochrome theme (oklch-derived neutrals), a gpui Global;
//! - [`motion`] — the zuse animation catalog over gpui `Animation` + cubic-bezier;
//! - [`state`] — `AppState` entity + `EngineHandle` (connect-or-embed engine);
//! - [`settings`] — persisted pane widths/collapse flags;
//! - [`shell`] — sidebar + main panel + right-pane scaffold + gate;
//! - [`loaders`] — zuse pulse loader, gradient spinner, boot splash.

mod account_usage;
pub mod app_menus;
pub mod app_update;
pub mod appearance;
pub mod appshots;
pub mod arcade;
mod asset_http;
pub mod attachments;
pub mod badges;
pub mod bedtime;
pub mod browser;
pub(crate) mod card;
pub mod change_requests;
pub mod changes;
mod chat_configuration;
pub(crate) mod chat_find;
pub(crate) mod cloud_destination;
pub(crate) mod cloud_settings;
pub(crate) mod computers;
pub(crate) mod squircle;
pub use zuse_engine::cloud_ssh;
mod background_work;
pub mod code_reviews;
mod comment_ui;
pub mod comments;
pub mod composer;
mod composer_dock;
mod composer_markdown;
pub mod context_items;
mod context_usage;
mod desktop_analytics;
pub mod desktop_import;
mod diagnostics;
mod dictation;
mod dither_bar;
pub mod edge_fade;
pub mod file_icons;
pub mod files;
pub mod frost;
mod git_controls;
mod github_handoff;
mod haptics;
pub mod history;
mod html_visual;
pub mod icons;
pub(crate) mod image_media;
pub(crate) mod image_viewer;
pub mod links;
pub mod loaders;
pub mod localization;
pub mod machine_setup_cards;
pub mod markdown;
pub mod motion;
mod new_thread_background_effects;
mod new_thread_background_image;
mod new_thread_background_mask;
pub mod notify;
pub mod onboarding;
pub mod orb;
pub mod overscroll;
pub mod pair_alert;
pub mod pickers;
mod plugin_logos;
pub mod popover;
mod port_forward;
mod pr_watch;
pub mod project_actions;
mod project_archive;
pub mod pull_request_card;
pub mod pull_request_detail;
mod pull_request_flows;
mod pull_request_link;
mod pull_request_media;
mod pull_request_review_hunk;
mod pull_request_skeleton;
#[cfg(test)]
mod pull_request_test_support;
pub mod pull_requests;
mod question_card;
pub mod queue;
pub mod rail;
mod recovery;
mod roll_text;
pub mod rounded_clip;
pub mod sensitive_text;
pub mod settings;
pub mod shell;
pub(crate) mod site_links;
pub mod sound;
pub mod state;
pub(crate) mod status_bar;
pub(crate) mod submit;
pub(crate) mod surface_chrome;
pub mod syntax_cache;
mod t3_import;
pub mod terminal;
pub mod theme;
pub mod theme_library;
pub mod toast;
mod todo_panel;
pub(crate) mod tool_images;
pub mod tooltip;
pub mod tour;
pub mod transcript;
mod turn_activity;
pub mod typography;
mod uploads;
pub mod visuals;
pub mod voice;
mod workflow_board;
mod workspace_links;

use std::path::PathBuf;

use futures::{FutureExt as _, StreamExt as _};
use gpui::{App, AppContext as _, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size};

pub use state::EngineBootConfig;
pub use zuse_protocol::HarnessId;

/// Everything the headed binary passes in (config/env resolution lives in
/// `apps/zuse`, not here).
#[derive(Debug, Clone)]
pub struct UiConfig {
    pub paired_target: Option<zuse_remote::PairedTarget>,
    /// Data directory — engine stores + `ui-settings.json`.
    pub data_dir: PathBuf,
    /// Localhost IPC port: connect if an engine daemon is listening, embed if not.
    pub ipc_port: u16,
    /// Edge base URL for the embedded engine.
    pub edge_url: String,
    /// Edge bearer; `None` runs offline.
    pub edge_token: Option<String>,
    /// Workspace org override for explicit dev-mode runs.
    pub org_id: Option<String>,
    /// WorkOS client id; `Some` makes the embedded headed engine require a
    /// production session before opening identity-scoped stores.
    pub workos_client_id: Option<String>,
    /// Harness for doc-command runs until per-chat config lands (M4).
    pub default_harness: HarnessId,
    /// Conversation URL passed by the OS on a cold launch.
    pub initial_url: Option<String>,
}

impl UiConfig {
    fn boot(&self) -> EngineBootConfig {
        EngineBootConfig {
            target: self.paired_target.clone().map(state::RemoteTarget::Paired),
            data_dir: self.data_dir.clone(),
            ipc_port: self.ipc_port,
            edge_url: self.edge_url.clone(),
            edge_token: self.edge_token.clone(),
            org_id: self.org_id.clone(),
            workos_client_id: self.workos_client_id.clone(),
            default_harness: self.default_harness,
        }
    }
}

/// What a dock-icon reopen needs to rebuild the main window after ⌘W closed it
/// (macOS keeps the process alive with just the menu bar, like zed).
struct ReopenState {
    state: gpui::Entity<state::AppState>,
    boot: EngineBootConfig,
}

impl gpui::Global for ReopenState {}

/// The app's public image transport, for review fixtures that show remote
/// artwork (repository owner avatars) the way the app does.
#[cfg(feature = "browser-fixture")]
pub fn fixture_http_client(
    runtime: tokio::runtime::Handle,
) -> std::sync::Arc<dyn gpui::http_client::HttpClient> {
    asset_http::AssetHttpClient::new(runtime)
}

/// Run the headed app: tokio bridge up, engine bootstrap kicked off (probe →
/// connect-or-embed), 1320×880 window (min 900×600) with [`shell::Shell`] as the
/// root view, boot splash overlaid until the engine reports ready.
/// Whether this process offers cloud computers at all: on unless the
/// `ZUSE_CLOUD_BETA=0` kill switch is set (see
/// `zuse_engine::cloud::beta_enabled`). Which accounts see them is
/// [`state::CloudAccess`]. Tests exercise the cloud UI.
pub(crate) fn cloud_beta() -> bool {
    if cfg!(test) {
        return true;
    }
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(zuse_engine::cloud::beta_enabled)
}

pub fn run_app(config: UiConfig) {
    // Retain ownership for the whole application lifetime. The bridge's
    // default runtime has only two workers, insufficient for a desktop engine.
    // The embedded engine runs here too, so it needs the engine's stacks.
    let runtime = zuse_engine::runtime().expect("desktop Tokio runtime");
    let runtime_handle = runtime.handle().clone();
    let shutdown = zuse_engine::desktop_shutdown::DesktopShutdown::default();
    let quit_shutdown = shutdown.clone();
    let app = gpui_platform::application()
        .with_assets(icons::Assets)
        .with_http_client(asset_http::AssetHttpClient::new(runtime_handle.clone()));
    let (url_tx, mut url_rx) = futures::channel::mpsc::unbounded::<String>();
    let callback_tx = url_tx.clone();
    app.on_open_urls(move |urls| {
        for url in urls {
            let _ = callback_tx.unbounded_send(url);
        }
    });
    if let Some(url) = config.initial_url.clone() {
        let _ = url_tx.unbounded_send(url);
    }
    // The browser hands GitHub's code back here, not through `zuse://`.
    let github_port =
        github_handoff::start(&runtime_handle, zuse_engine::cloud_origin(), url_tx.clone());
    zuse_viewport::cloud_repositories::set_github_return_port(github_port);
    // Dock-icon click with no window (⌘W closed it): rebuild the main window
    // around the still-running engine — zed does the same via `on_reopen`
    // (crates/zed/src/main.rs `app.on_reopen`).
    app.on_reopen(|cx| {
        if cx.windows().is_empty()
            && let Some(reopen) = cx.try_global::<ReopenState>()
        {
            let (state, boot) = (reopen.state.clone(), reopen.boot.clone());
            open_main_window(state, boot, cx);
        }
    });
    app.run(move |cx: &mut App| {
        let quit_runtime = runtime_handle.clone();
        gpui_tokio::init_from_handle(cx, runtime_handle);
        gpui_base::init(cx);
        let mut boot = config.boot();
        let data_dir = boot.data_dir.clone();
        let ui_settings = settings::UiSettings::load(&data_dir);
        // The one boot every window of this run shares.
        if boot.target.is_none()
            && let Some(distro) = &ui_settings.wsl_only
            && zuse_wsl::installed()
        {
            let engine = state::WslOnly::new(distro.clone(), boot.ipc_port);
            boot.target = Some(state::RemoteTarget::WslOnly(engine));
        }
        settings::init(ui_settings.clone(), data_dir.clone(), cx);
        bedtime::init(data_dir.clone(), cx);
        composer::draft_disk::init(&data_dir, cx);
        let needs_installed_fonts = matches!(
            ui_settings.ui_font_family,
            typography::UiFontFamily::Installed(_)
        ) || matches!(
            ui_settings.terminal_font_family,
            typography::UiFontFamily::Installed(_)
        ) || matches!(
            ui_settings.code_font_family,
            typography::UiFontFamily::Installed(_)
        );
        let font_availability = typography::register_fonts_for_startup(cx, needs_installed_fonts);
        // Typography first: theme installation reads the effective family, so
        // the first frame has the final font and palette without a flash.
        typography::init(
            ui_settings.ui_font_family.clone(),
            ui_settings.ui_font_size,
            ui_settings.terminal_font_family.clone(),
            ui_settings.terminal_font_size,
            ui_settings.code_font_family.clone(),
            ui_settings.code_font_size,
            font_availability,
            cx,
        );
        theme_library::init(data_dir.clone(), cx);
        appearance::init(
            ui_settings.appearance,
            ui_settings.theme_selection,
            ui_settings.accent,
            ui_settings.surface,
            cx,
        );
        history::init(
            ui_settings.git_history_columns,
            ui_settings.git_history_column_widths,
            ui_settings.git_history_column_order,
            ui_settings.git_history_author_display,
            cx,
        );
        zuse_viewport::intern_avatar::set_mascot_style(ui_settings.mascot_style, cx);
        zuse_viewport::privacy::set_hidden(ui_settings.hide_sensitive_text, cx);
        motion::init(
            ui_settings.reduce_motion,
            ui_settings.pause_animations_in_background,
            cx,
        );
        composer::init(cx, ui_settings.composer_send_behavior);
        appshots::set_enabled(ui_settings.appshots_enabled);
        terminal::panel::init(cx);
        app_menus::init(cx);
        app_update::AppUpdate::init(boot.edge_url.clone(), data_dir.clone(), cx);
        cx.register_url_scheme("zuse").detach();

        // Before any state exists: every state follows the one account.
        state::cloud_account::init(cx);
        let state = cx.new(|cx| {
            let mut state = state::AppState::new();
            state.watch_clock_transitions(cx);
            state
        });
        desktop_analytics::bind(&state, cx);
        let url_state = state.clone();
        cx.spawn(async move |cx| {
            while let Some(url) = url_rx.next().await {
                url_state.update(cx, |state, cx| state.open_deep_link(&url, cx));
            }
        })
        .detach();
        // Banner clicks land on the notified chat. The AppKit delegate fires
        // mid-event, so hop through a channel rather than updating inline.
        let (click_tx, mut click_rx) = futures::channel::mpsc::unbounded::<String>();
        notify::on_click(move |chat_id| {
            let _ = click_tx.unbounded_send(chat_id);
        });
        let click_state = state.clone();
        cx.spawn(async move |cx| {
            while let Some(target) = click_rx.next().await {
                let _ = cx.update(|cx| open_notification_target(target, &click_state, cx));
            }
        })
        .detach();
        state::AppState::bootstrap(state.clone(), boot.clone(), cx);
        // Devices asking to connect are announced on every screen.
        pair_alert::start(state.clone(), cx);

        // Graceful teardown: an in-process engine drains live runs and flushes
        // doc snapshots before the process exits (remote engines outlive us).
        let quit_state = state.clone();
        cx.on_app_quit(move |cx| {
            settings::flush(cx);
            let analytics_states = desktop_analytics::states(cx);
            let drains: Vec<_> = analytics_states
                .iter()
                .filter_map(|state| {
                    state.update(cx, |state, cx| state.finish_desktop_analytics(cx))
                })
                .collect();
            let engine = quit_state.read(cx).engine().cloned();
            // Quit means stop: agents come back only from a restart the user
            // asked for, however long until Zuse is next opened.
            app_update::install_on_quit(cx);
            // GPUI drops quit-hook futures after 200 ms. Keep the engine drain
            // on the runtime so a cancelled UI observer cannot cancel it too.
            // Windows returns from run(), so finish() below can join the engine.
            // Only the analytics flush needs GPUI to keep polling UI tasks.
            #[cfg(windows)]
            let (flushed, flush_done) = tokio::sync::oneshot::channel();
            let completion = quit_shutdown.start(&quit_runtime, async move {
                let _ = tokio::time::timeout(
                    // Leave time for engine cleanup before GPUI stops polling UI
                    // tasks; telemetry must not hold up durable shutdown.
                    std::time::Duration::from_millis(100),
                    futures::future::join_all(drains),
                )
                .await;
                #[cfg(windows)]
                let _ = flushed.send(());
                if let Some(handle) = engine {
                    handle.shutdown().await
                }
            });
            #[cfg(not(windows))]
            let termination =
                quit_shutdown.before_termination(&quit_runtime, std::time::Duration::from_secs(15));
            async move {
                #[cfg(windows)]
                {
                    drop(completion);
                    let _ = flush_done.await;
                }
                #[cfg(not(windows))]
                let _ = completion.await;
                drop(analytics_states);
                #[cfg(not(windows))]
                drop(termination);
            }
        })
        .detach();

        cx.set_global(ReopenState {
            state: state.clone(),
            boot: boot.clone(),
        });
        let status_bar_state = state.clone();
        open_main_window(state, boot, cx);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        start_appshot_service(data_dir, cx);
        start_status_bar_service(&status_bar_state, cx);
        // Native menu bar — macOS gets the standard app menu (About/Services/
        // Hide/Quit ⌘Q), Edit clipboard verbs routed to the focused input, and
        // a Window menu (⌘M/⌘W). Without this, `NSApp.mainMenu` stays nil: no
        // Cmd+Q, and nothing for the system menu bar to show. Set after
        // `open_main_window` because `Shell::new` ran `apply_keymap`
        // synchronously, so `set_menus` reads the final bindings for the ⌘-key
        // equivalents (gpui snapshots the keymap at set time).
        cx.set_menus(app_menus::app_menus(cx));
        cx.activate(true);
    });
    shutdown.finish(
        runtime,
        std::time::Duration::from_secs(15),
        std::time::Duration::from_secs(2),
    );
}

/// Keep remote workspaces in the current window; each retains its own engine and drafts.
pub(crate) fn open_remote_workspace(
    target: state::RemoteTarget,
    window: &mut gpui::Window,
    cx: &mut App,
) {
    let Some(shell) = window.root::<shell::Shell>().flatten() else {
        return;
    };
    cx.defer(move |cx| {
        shell.update(cx, |shell, cx| shell.open_remote_workspace(target, cx));
    });
}

pub(crate) fn open_cloud_window(target: state::CloudTarget, cx: &mut App) {
    open_cloud_window_with_draft(target, None, cx);
}
pub(crate) fn open_cloud_window_with_draft(
    target: state::CloudTarget,
    draft: Option<(String, String, bool)>,
    cx: &mut App,
) {
    let Some(reopen) = cx.try_global::<ReopenState>() else {
        return;
    };
    let mut boot = reopen.boot.clone();
    // Window drafts and tab restoration belong to this account/workspace.
    // This directory never hosts an embedded engine or account credentials.
    use sha2::{Digest, Sha256};
    let key = Sha256::digest(format!("{}\0{}", target.subject, target.workspace).as_bytes());
    boot.data_dir = boot.data_dir.join("cloud-ui").join(format!("{key:x}"));
    boot.target = Some(state::RemoteTarget::Cloud(target));
    let state = cx.new(|cx| {
        let mut state = state::AppState::new();
        state.pending_cloud_resume = draft;
        state.watch_clock_transitions(cx);
        state
    });
    state::AppState::bootstrap(state.clone(), boot.clone(), cx);
    open_main_window(state, boot, cx);
    cx.activate(true);
}

/// Bring Zuse forward, reopening the main window first if ⌘W closed it.
pub(crate) fn activate_main_window(cx: &mut App) {
    cx.activate(true);
    if cx.windows().is_empty()
        && let Some(reopen) = cx.try_global::<ReopenState>()
    {
        let (state, boot) = (reopen.state.clone(), reopen.boot.clone());
        open_main_window(state, boot, cx);
    }
}

/// A clicked banner: bring Zuse forward on its chat or settings destination,
/// reopening the main window first if ⌘W closed it.
fn open_notification_target(target: String, state: &gpui::Entity<state::AppState>, cx: &mut App) {
    activate_main_window(cx);
    let shell = cx
        .windows()
        .into_iter()
        .find_map(|window| window.downcast::<shell::Shell>());
    match shell {
        Some(shell) => {
            let _ = shell.update(cx, |shell, window, cx| {
                window.activate_window();
                if target == notify::AGENT_UPDATES_TARGET {
                    shell.open_settings(shell::SettingsSection::Harnesses, cx);
                } else if target == notify::PAIR_REQUESTS_TARGET {
                    // The alert shows over every screen; Devices lists them too.
                    shell.open_settings(shell::SettingsSection::Devices, cx);
                } else {
                    shell.open_chat(target, cx);
                }
            });
        }
        None if target != notify::AGENT_UPDATES_TARGET
            && target != notify::PAIR_REQUESTS_TARGET =>
        {
            state.update(cx, |state, cx| state.select_chat(Some(target), cx))
        }
        None => {}
    }
}

fn start_status_bar_service(state: &gpui::Entity<state::AppState>, cx: &mut App) {
    let mut actions = status_bar::init();
    // Keep the menu bar snapshot fresh even after ⌘W closes every Shell window.
    cx.observe(state, |state, cx| {
        if cx.windows().is_empty() {
            sync_status_bar_from_state(state.read(cx), cx);
        }
    })
    .detach();
    cx.spawn(async move |cx| {
        let mut pending = std::collections::VecDeque::new();
        loop {
            let action = match pending.pop_front() {
                Some(action) => action,
                None => match actions.next().await {
                    Some(action) => action,
                    None => break,
                },
            };
            match action {
                status_bar::StatusBarAction::CaptureAppshot => {
                    #[cfg(any(target_os = "macos", target_os = "linux"))]
                    {
                        if !appshots::capture_allowed() {
                            continue;
                        }
                        let (zuse_active, identity) = cx.update(|cx| {
                            let active = cx.active_window().is_some();
                            if active {
                                cx.hide();
                            }
                            (active, current_appshot_identity(cx))
                        });
                        // Let the NSMenu fade out (or Zuse hide) before capturing the
                        // frontmost window so neither overlaps the screenshot.
                        let delay = if zuse_active {
                            std::time::Duration::from_millis(220)
                        } else {
                            std::time::Duration::from_millis(100)
                        };
                        cx.background_executor().timer(delay).await;
                        if !appshots::capture_allowed() {
                            continue;
                        }
                        let capture = cx
                            .background_executor()
                            .spawn(async { appshots::capture_active_window().await })
                            .await;
                        // Coalesce stale CaptureAppshot repeats queued while capture was
                        // in flight so focus changes from delivery cannot trigger a second
                        // capture of the wrong window.
                        while let Some(Some(next)) = actions.next().now_or_never() {
                            if !matches!(next, status_bar::StatusBarAction::CaptureAppshot) {
                                pending.push_back(next);
                            }
                        }
                        cx.update(|cx| deliver_appshot(capture, identity, cx));
                    }
                }
                status_bar::StatusBarAction::OpenIntern {
                    window_id,
                    computer_key,
                    chat_id,
                }
                | status_bar::StatusBarAction::OpenThread {
                    window_id,
                    computer_key,
                    chat_id,
                } => {
                    cx.update(|cx| {
                        let target_shell = match window_id {
                            Some(id) => cx
                                .windows()
                                .into_iter()
                                .find(|window| window.window_id() == id)
                                .and_then(|window| window.downcast::<shell::Shell>()),
                            None => {
                                activate_main_window(cx);
                                cx.windows()
                                    .into_iter()
                                    .find_map(|window| window.downcast::<shell::Shell>())
                            }
                        };
                        let Some(shell) = target_shell.or_else(|| {
                            // If the last window was closed via ⌘W and this row belongs
                            // to the primary computer, reopen the primary window.
                            if cx.windows().is_empty() && computer_key.is_empty() {
                                activate_main_window(cx);
                                cx.windows()
                                    .into_iter()
                                    .find_map(|window| window.downcast::<shell::Shell>())
                            } else {
                                None
                            }
                        }) else {
                            return;
                        };
                        cx.activate(true);
                        let _ = shell.update(cx, |shell, window, cx| {
                            window.activate_window();
                            shell.open_intern_chat_on(&computer_key, chat_id, cx);
                        });
                    });
                }
                status_bar::StatusBarAction::OpenApp => {
                    cx.update(|cx| {
                        activate_main_window(cx);
                        if let Some(shell) = cx
                            .windows()
                            .into_iter()
                            .find_map(|window| window.downcast::<shell::Shell>())
                        {
                            let _ = shell.update(cx, |_, window, _| {
                                window.activate_window();
                            });
                        }
                    });
                }
                status_bar::StatusBarAction::OpenSettings => {
                    cx.update(|cx| {
                        activate_main_window(cx);
                        if let Some(shell) = cx
                            .windows()
                            .into_iter()
                            .find_map(|window| window.downcast::<shell::Shell>())
                        {
                            let _ = shell.update(cx, |shell, window, cx| {
                                window.activate_window();
                                shell.open_last_settings(cx);
                            });
                        }
                    });
                }
                status_bar::StatusBarAction::Quit => {
                    cx.update(app_menus::request_quit);
                }
            }
        }
    })
    .detach();
}

/// Fallback status-bar refresh when no `Shell` window is open (after ⌘W).
/// Reads directly from the primary `AppState` so thread statuses and Intern
/// lists stay current without reopening a window.
fn sync_status_bar_from_state(state: &state::AppState, cx: &App) {
    let now = chrono::Utc::now();
    let ui_settings = settings::current(cx);
    let interns = if state.interns_enabled(cx) {
        let supported = state
            .engine()
            .is_some_and(|e| e.engine_info().supports(zuse_protocol::interns::CAPABILITY));
        state
            .interns
            .iter()
            .filter(|intern| {
                supported && intern.status != zuse_protocol::interns::InternStatus::Archived
            })
            .map(|intern| {
                let face = shell::intern_face_in_state(state, intern);
                status_bar::StatusIntern {
                    id: intern.id.clone(),
                    window_id: None,
                    computer_key: String::new(),
                    chat_id: intern.coordinator_chat_id.clone(),
                    name: intern.config.name.clone(),
                    avatar: face.avatar,
                    avatar_image: intern.config.avatar_image.clone(),
                    mood: face.mood,
                }
            })
            .collect()
    } else {
        Vec::new()
    };

    let threads = status_bar::sort_and_limit_threads(
        state
            .sidebar_chats(now, None)
            .into_iter()
            .filter(|(_, chat)| !state.is_intern_row(chat))
            .map(|(status, chat)| {
                let recency = chat.last_message_at.unwrap_or(chat.created_at);
                (
                    recency,
                    status_bar::StatusThread {
                        window_id: None,
                        computer_key: String::new(),
                        chat_id: chat.id.clone(),
                        title: status_bar::format_thread_title(chat.title.as_deref()),
                        status,
                    },
                )
            })
            .collect(),
    );

    let combo = ui_settings.keymap.get(settings::ShortcutId::CaptureAppshot);
    status_bar::sync(status_bar::StatusBarSnapshot {
        interns,
        threads,
        appshot_shortcut: (!combo.is_empty()).then(|| combo.to_owned()),
        appshots_enabled: ui_settings.appshots_enabled,
        mascot_style: zuse_viewport::intern_avatar::mascot_style(cx),
    });
}

fn restored_main_window_bounds(cx: &App) -> (Bounds<gpui::Pixels>, Option<gpui::DisplayId>) {
    let fallback = (Bounds::centered(None, size(px(1320.), px(880.)), cx), None);
    let Some(saved) = settings::current(cx).window_geometry else {
        return fallback;
    };
    let displays = cx.displays();
    let primary = cx
        .primary_display()
        .and_then(|primary| {
            displays
                .iter()
                .position(|display| display.id() == primary.id())
        })
        .unwrap_or(0);
    let geometries: Vec<_> = displays
        .iter()
        .map(|display| {
            let mut geometry = settings::WindowGeometry::from_bounds(display.visible_bounds());
            geometry.display_uuid = display.uuid().ok();
            geometry
        })
        .collect();
    saved
        .restore(&geometries, primary)
        .map_or(fallback, |(index, geometry)| {
            (geometry.bounds(), Some(displays[index].id()))
        })
}

fn save_main_window_geometry(window: &gpui::Window, cx: &mut App) {
    save_window_geometry(window, true, cx);
}

/// `query_display: false` keeps the display recorded by the last bounds
/// change. The close path must not query displays: on X11 the should-close
/// callback runs while the platform client is mutably borrowed, and the
/// display lookup panicked — killing the app before its quit hooks (engine
/// drain, install-on-quit) could run.
fn save_window_geometry(window: &gpui::Window, query_display: bool, cx: &mut App) {
    if window.is_fullscreen() {
        return;
    }
    // macos infers maximization from screen-sized bounds, including ordinary
    // windows; other desktop backends report a distinct maximized variant.
    let WindowBounds::Windowed(bounds) = window.window_bounds() else {
        return;
    };
    let mut geometry = settings::WindowGeometry::from_bounds(bounds);
    geometry.display_uuid = if query_display {
        window.display(cx).and_then(|display| display.uuid().ok())
    } else {
        settings::current(cx)
            .window_geometry
            .and_then(|saved| saved.display_uuid)
    };
    if geometry.is_valid() {
        settings::update(settings::SavePolicy::Debounced, cx, |settings| {
            settings.window_geometry = Some(geometry);
        });
    }
}

fn observe_main_window_geometry<T: 'static>(window: &mut gpui::Window, cx: &gpui::Context<T>) {
    cx.observe_window_bounds(window, |_, window, cx| {
        save_main_window_geometry(window, cx);
    })
    .detach();
}

fn open_main_window(
    state: gpui::Entity<state::AppState>,
    boot: EngineBootConfig,
    cx: &mut App,
) -> gpui::WindowHandle<shell::Shell> {
    desktop_analytics::register(&state, cx);
    let (bounds, display_id) = restored_main_window_bounds(cx);
    let handle = cx
        .open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                display_id,
                window_min_size: Some(size(px(900.), px(600.))),
                // `kind` is deliberately left at its default `WindowKind::Normal`
                // (gpui platform.rs WindowOptions::default), which on macOS maps
                // to `NSNormalWindowLevel` (gpui_macos window.rs) — same as zed's
                // main window. Nothing here raises the window level or touches
                // presentation options; the "menu bar never appears" symptom came
                // from the missing `set_menus` call (nil `NSApp.mainMenu`), not
                // from window kind/level, and `appears_transparent` only affects
                // the titlebar, not the menu bar.
                // macOS: frameless-inset chrome like the original Electron app
                // (`titleBarStyle: "hiddenInset"`, traffic lights at 14,15 —
                // feature-inventory §1.1). The strip is custom-drawn. Windows
                // still needs a native title for taskbar previews and Alt+Tab. On
                // Linux/Windows `appears_transparent` hides the system titlebar
                // for our custom-drawn chrome; harmless where unsupported.
                titlebar: Some(TitlebarOptions {
                    title: cfg!(target_os = "windows").then(|| "Zuse".into()),
                    appears_transparent: true,
                    // Native lights are 14px tall: top 14 → center 21, matching
                    // the 38px titlebar row with 4px top-only content padding.
                    traffic_light_position: Some(gpui::point(px(14.), px(14.))),
                }),
                // Our own titlebar strip drags the window (WindowControlArea::
                // Drag + start_window_move) — mark the content view app-owned
                // so AppKit neither dead-zones the strip nor delays clicks.
                app_owns_titlebar_drag: true,
                // Linux: request client-side decorations — zuse draws its own
                // unified titlebar and (under CSD) its own caption buttons
                // (shell.rs `render_linux_caption_controls`). Leaving this unset
                // requests SERVER decorations, which stacked a compositor
                // titlebar on top of the app's chrome under sway/KDE, while
                // compositors without SSD support (GNOME) went client-side
                // anyway — frameless, and before the shell drew caption buttons,
                // with no window controls at all. The compositor can still
                // override via xdg-decoration negotiation; the shell re-resolves
                // what to draw every frame.
                window_decorations: cfg!(target_os = "linux")
                    .then_some(gpui::WindowDecorations::Client),
                // Frosted shell (macOS): blur the desktop behind the window; the
                // shell paints its frost surface translucent so the sidebar reads
                // as glass (shell.rs root). Elsewhere blur support is compositor
                // roulette — stay opaque.
                // One source of truth with the re-apply loop in `appearance::apply`
                // — if these two ever disagree, vibrancy dies on the first theme
                // change and never comes back.
                window_background: theme::Theme::of(cx).window_background_appearance(),
                app_id: Some("zuse".into()),
                ..Default::default()
            },
            move |window, cx| {
                window.set_rem_size(px(typography::font_size(cx).pixels()));
                // React to the user flipping macOS between light and dark. Detached:
                // the subscription lives as long as the window does, and the window
                // owns nothing that would drop it early.
                appearance::observe_window(window, cx).detach();
                let close_state = state.downgrade();
                let shell = cx.new(|cx| {
                    observe_main_window_geometry(window, cx);
                    shell::Shell::new(state, boot, cx)
                });
                save_main_window_geometry(window, cx);
                let weak_shell = shell.downgrade();
                window.on_window_should_close(cx, move |window, cx| {
                    let should_close = weak_shell
                        .update(cx, |shell, cx| shell.prepare_window_close(cx))
                        .unwrap_or(true);
                    if should_close {
                        if let Some(state) = close_state.upgrade() {
                            let primary = cx.try_global::<ReopenState>().is_some_and(|reopen| {
                                reopen.state.entity_id() == state.entity_id()
                            });
                            let drained = state.update(cx, |state, cx| {
                                state.desktop_foreground(false, cx);
                                (!primary)
                                    .then(|| state.finish_desktop_analytics(cx))
                                    .flatten()
                            });
                            if let Some(drained) = drained {
                                let task = gpui_tokio::Tokio::spawn(cx, async move {
                                    let _ = tokio::time::timeout(
                                        std::time::Duration::from_secs(3),
                                        drained,
                                    )
                                    .await;
                                });
                                cx.spawn(async move |_| {
                                    let _ = task.await;
                                    drop(state);
                                })
                                .detach();
                            }
                        }
                        save_window_geometry(window, false, cx);
                        settings::flush(cx);
                        // Refresh the status bar after this window closes so closed
                        // cloud windows drop their rows and windowless state stays live.
                        cx.defer(|cx| {
                            if cx.windows().is_empty()
                                && let Some(reopen) = cx.try_global::<ReopenState>()
                            {
                                sync_status_bar_from_state(reopen.state.read(cx), cx);
                            }
                        });
                    }
                    should_close
                });
                shell
            },
        )
        .expect("failed to open window");
    // Belt and braces: assert the blur once the window actually exists. The
    // `WindowOptions` value is applied during creation, before the view is
    // attached; re-pushing it here means a window is never left opaque.
    appearance::reapply_window_background(cx);
    handle
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn start_appshot_service(activation_dir: std::path::PathBuf, cx: &mut App) {
    let mut shortcuts = appshots::start_global_shortcut(activation_dir);
    cx.spawn(async move |cx| {
        while shortcuts.next().await.is_some() {
            if !appshots::capture_allowed() {
                continue;
            }
            let Some((capture, identity)) = cx.update(|cx| {
                let capture = start_appshot_capture(cx)?;
                Some((capture, current_appshot_identity(cx)))
            }) else {
                continue;
            };
            let capture = capture.await;
            // Coalesce presses made while capture was in flight. Delivery
            // focuses Zuse; replaying old activations would capture the wrong
            // app or show a misleading self-capture error after success.
            while matches!(shortcuts.next().now_or_never(), Some(Some(()))) {}
            cx.update(|cx| deliver_appshot(capture, identity, cx));
        }
    })
    .detach();
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn current_appshot_identity(cx: &mut App) -> shell::AppshotDeliveryIdentity {
    if let Some(handle) = cx
        .window_stack()
        .unwrap_or_else(|| cx.windows())
        .into_iter()
        .find_map(|handle| handle.downcast::<shell::Shell>())
    {
        if let Ok(identity) = handle.update(cx, |shell, _, cx| shell.appshot_capture_identity(cx)) {
            return identity;
        }
    }
    cx.try_global::<ReopenState>()
        .map(|reopen| {
            let state = reopen.state.read(cx);
            shell::AppshotDeliveryIdentity {
                profile_binding: state.engine().and_then(|engine| {
                    engine
                        .engine_info()
                        .capabilities
                        .iter()
                        .find(|cap| cap.starts_with("workspace-runtime-binding:"))
                        .cloned()
                }),
                account: state.cloud_user_id().map(str::to_owned),
                organization: state.cloud_organization_id().map(str::to_owned),
                canvas: None,
            }
        })
        .unwrap_or_default()
}

/// Check viewer focus on the UI thread before any native capture or portal
/// request. Portals do not identify the source window, so their backends cannot
/// reject Zuse after the picker or capture has already started.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn start_appshot_capture(
    cx: &mut App,
) -> Option<gpui::Task<Result<appshots::CapturedAppshot, appshots::CaptureError>>> {
    if cx.active_window().is_some() {
        return None;
    }
    Some(
        cx.background_executor()
            .spawn(async { appshots::capture_active_window().await }),
    )
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn deliver_appshot(
    result: Result<appshots::CapturedAppshot, appshots::CaptureError>,
    identity: shell::AppshotDeliveryIdentity,
    cx: &mut App,
) {
    use std::collections::VecDeque;
    use std::sync::{Mutex, OnceLock};

    fn pending()
    -> &'static Mutex<VecDeque<(shell::AppshotDeliveryIdentity, appshots::CapturedAppshot)>> {
        static PENDING: OnceLock<
            Mutex<VecDeque<(shell::AppshotDeliveryIdentity, appshots::CapturedAppshot)>>,
        > = OnceLock::new();
        PENDING.get_or_init(|| Mutex::new(VecDeque::new()))
    }

    if matches!(
        result,
        Err(appshots::CaptureError::Cancelled | appshots::CaptureError::SelfCapture)
    ) {
        return;
    }
    let mut captures = pending()
        .lock()
        .map(|mut queue| queue.drain(..).collect::<VecDeque<_>>())
        .unwrap_or_default();
    let error = match result {
        Ok(appshot) => {
            captures.push_back((identity.clone(), appshot));
            None
        }
        Err(error) => Some(error),
    };
    let handle = cx
        .window_stack()
        .unwrap_or_else(|| cx.windows())
        .into_iter()
        .filter_map(|handle| handle.downcast::<shell::Shell>())
        .find(|handle| {
            handle
                .read_with(cx, |shell, cx| {
                    shell.accepts_appshot_identity(&identity, cx)
                })
                .unwrap_or(false)
        })
        .or_else(|| {
            if identity.canvas.is_some() {
                return None;
            }
            let reopen = cx.try_global::<ReopenState>()?;
            let state = reopen.state.read(cx);
            if state.cloud_user_id() != identity.account.as_deref()
                || state.cloud_organization_id() != identity.organization.as_deref()
            {
                return None;
            }
            Some(open_main_window(
                reopen.state.clone(),
                reopen.boot.clone(),
                cx,
            ))
        });
    let Some(handle) = handle else {
        let current = current_appshot_identity(cx);
        captures.retain(|(scope, _)| {
            scope.canvas.is_none()
                && scope.account == current.account
                && scope.organization == current.organization
        });
        if !captures.is_empty() {
            let count = captures.len();
            if let Ok(mut queue) = pending().lock() {
                queue.extend(captures);
            }
            tracing::warn!(
                count,
                "Appshot captured with no Zuse window; preserving it for the next delivery"
            );
        }
        return;
    };
    let captured = !captures.is_empty();
    cx.activate(true);
    let _ = handle.update(cx, |shell, window, cx| {
        window.activate_window();
        for (scope, appshot) in captures {
            shell.receive_scoped_appshot(scope, appshot, window, cx);
        }
        if let Some(error) = error {
            if shell.accepts_appshot_identity(&identity, cx) {
                shell.show_appshot_error(error.to_string(), window, cx);
            }
        }
    });
    if captured {
        appshots::foreground_after_capture();
    }
}

mod cloud_history;

pub mod simulator;
/// Render the real native Cloud adapter against an isolated scripted controller.
#[cfg(feature = "appshots-fixture")]
pub fn cloud_computer_fixture(
    client: zuse_rpc::RpcClient,
    seed: serde_json::Value,
    cx: &mut gpui::App,
) -> gpui::AnyWindowHandle {
    cloud_history::fixture(client, seed, cx)
}

/// Scripted cached-first native history fixture; never attaches guest execution.
#[cfg(feature = "appshots-fixture")]
pub fn cloud_saved_history_fixture(
    client: zuse_rpc::RpcClient,
    cx: &mut gpui::App,
) -> gpui::AnyWindowHandle {
    cloud_history::saved_fixture(client, cx)
}
