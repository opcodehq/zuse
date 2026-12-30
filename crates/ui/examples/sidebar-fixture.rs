//! Isolated native sidebar review fixture.
//! ZUSE_SIDEBAR_BY_PROJECT groups by project, with a remote clone of the local repository.
//! ZUSE_SIDEBAR_CONNECTED=<count> uses separate computer shells to review the unified sidebar.
//! ZUSE_SIDEBAR_PINS keeps the pinned chats in that view too, and pins the open chat.
//! ZUSE_SIDEBAR_WHATS_NEW opens the "What's new" dialog (a number picks a release, 0 = newest).
//! ZUSE_SIDEBAR_WINDOW=WIDTHxHEIGHT sizes the window. ZUSE_SIDEBAR_ACTIVITY=1 (or `collapsed`) shows Activity.
//! ZUSE_SIDEBAR_RAIL shows the icon rail beside the list.
//! ZUSE_SIDEBAR_KEEP_AWAKE is what each engine says about keeping its computer awake, as a JSON list.
use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};
use zuse_ui::*;

fn main() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    let _guard = runtime.enter();
    tracing_subscriber::fmt().with_env_filter("warn").init();
    let temp = tempfile::tempdir()?;
    let data = temp.path().to_path_buf();
    gpui_platform::application().with_assets(icons::Assets).run(move |cx| {
        gpui_tokio::init(cx); gpui_base::init(cx);
        let mut settings = settings::UiSettings::default();
        settings.sidebar_show_branch = true;
        settings.sidebar_compact = std::env::var_os("ZUSE_SIDEBAR_COMPACT").is_some();
        if settings.sidebar_compact {
            settings.sidebar_project_density = settings::SidebarDensity::Compact;
        }
        settings.sidebar_show_project_label = std::env::var_os("ZUSE_SIDEBAR_HIDE_LABEL").is_none();
        let by_project = std::env::var_os("ZUSE_SIDEBAR_BY_PROJECT").is_some();
        settings.sidebar_organization = if by_project { settings::SidebarOrganization::ByProject } else { settings::SidebarOrganization::InOneList };
        settings.sidebar_width = 310.0;
        settings.experimental_navigation_rail = std::env::var_os("ZUSE_SIDEBAR_RAIL").is_some();
        // ZUSE_SIDEBAR_ACTIVITY shows the Activity layout; `collapsed` folds every shelf.
        if let Ok(activity) = std::env::var("ZUSE_SIDEBAR_ACTIVITY") {
            settings.sidebar_layout = zuse_protocol::activity::SidebarLayout::Activity;
            if activity == "collapsed" {
                settings.sidebar_collapsed_shelves.push("active".into());
            }
        }
        if std::env::var_os("ZUSE_SIDEBAR_CONNECTED").is_none() || std::env::var_os("ZUSE_SIDEBAR_PINS").is_some() {
            settings.sidebar_pins_mut("local".into()).extend(["chat-0".into(), "chat-1".into()]);
        }
        if std::env::var_os("ZUSE_SIDEBAR_PINS").is_some() {
            settings.sidebar_pins_mut("local".into()).push("browser-fixture".into());
        }
        let project_path = data.join("fieldnotes");
        std::fs::create_dir_all(project_path.join("public")).unwrap();
        std::fs::write(project_path.join("public/favicon.svg"), r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><rect x="1" y="1" width="22" height="22" rx="6" fill="#668cf5"/><path d="M7 6h11v3h-8v3h6v3h-6v4H7Z" fill="white"/></svg>"##).unwrap();
        settings.surface = zuse_theme::SurfacePreference::Frosted;
        settings.save(&data).unwrap();
        settings::init(settings.clone(), data.clone(), cx);
        let fonts = typography::register_fonts(cx);
        typography::init(settings.ui_font_family.clone(), settings.ui_font_size, settings.terminal_font_family.clone(), settings.terminal_font_size, settings.code_font_family.clone(), settings.code_font_size, fonts, cx);
        theme_library::init(data.clone(), cx);
        appearance::init(if std::env::var_os("ZUSE_PALETTE_LIGHT").is_some() { appearance::AppearanceMode::Light } else { appearance::AppearanceMode::Dark }, settings.theme_selection, settings.accent, settings.surface, cx);
        history::init(settings.git_history_columns, settings.git_history_column_widths,
            settings.git_history_column_order, settings.git_history_author_display, cx);
        composer::init(cx, settings.composer_send_behavior); terminal::panel::init(cx); app_menus::init(cx);
        let state = cx.new(|_| {
            let mut s = state::AppState::new();
            s.connection = zuse_protocol::view::ConnectionStatus::Ready;
            s.workspace_scope = Some(zuse_protocol::WorkspaceScope::Local);
            if std::env::var_os("ZUSE_SIDEBAR_ACCOUNT").is_some() {
                s.workspace_scope = Some(zuse_protocol::WorkspaceScope::Synced);
                s.auth = Some(zuse_protocol::AuthState::SignedIn {
                    user: zuse_protocol::UserProfile { id: "fixture-user".into(), email: "alex@example.test".into(), name: Some("Alex".into()) },
                    org_id: Some("fixture-org".into()),
                });
            }
            s.local_device_id = Some("local".into());
            s.devices = vec![serde_json::from_value(serde_json::json!({"id":"local","name":"This device","platform":std::env::consts::OS,"lastSeenAt":null})).unwrap()];
            s.selected_chat = Some("browser-fixture".into()); s.selected_space = Some("project".into());
            s.auto_selected = true; s.chats_synced = true; s.spaces_synced = true;
            s.spaces = vec![serde_json::from_value(serde_json::json!({"id":"project","deviceId":"local","path":project_path,"createdAt":"2026-09-08T00:00:00Z"})).unwrap()];
            s.chats = vec![serde_json::from_value(serde_json::json!({"id":"browser-fixture","deviceId":"local","spaceId":"project","title":"Build the Fieldnotes workspace","archived":false,"createdAt":"2026-09-08T00:00:00Z","config":{"harness":"claude-code","model":"claude-sonnet-4-6","reasoning":null,"sandbox":"workspace-write"}})).unwrap()];

            for (ix, title) in ["Polish the command palette", "Fix authentication redirects", "Add deployment status", "Review pull request comments", "Improve keyboard navigation", "Update project documentation", "Refine composer spacing", "Audit chat sync", "Build settings search"].iter().enumerate() {
                let mut chat = s.chats[0].clone();
                chat.id = format!("chat-{ix}");
                chat.title = Some((*title).into());
                chat.branch = Some(format!("fieldnotes/{}", title.to_lowercase().replace(' ', "-")));
                chat.source_context = Some(zuse_protocol::ConversationSourceContext {
                    checkout_id: "fixture-checkout".into(), repo_root: "/tmp/fieldnotes".into(),
                    cwd: "/tmp/fieldnotes".into(), branch: chat.branch.clone().unwrap(),
                    head_sha: None, observed_at: chrono::Utc::now(),
                });
                chat.created_at = chrono::Utc::now() - chrono::Duration::minutes((ix as i64 + 1) * 17);
                s.chats.push(chat);
            }
            s.devices.push(serde_json::from_value(serde_json::json!({"id":"remote","name":"Build server","platform":"linux","lastSeenAt":chrono::Utc::now()})).unwrap());
            s.spaces.push(serde_json::from_value(serde_json::json!({"id":"backend","deviceId":"remote","name":"API server","path":"/projects/backend","createdAt":chrono::Utc::now()})).unwrap());
            for ix in [2, 3, 5, 7, 8] {
                s.chats[ix].device_id = "remote".into();
                s.chats[ix].space_id = Some("backend".into());
            }
            for ix in [1, 2, 4, 8] {
                let chat = s.chats[ix].clone();
                let source = chat.source_context.as_ref().unwrap();
                s.fixture_sidebar_change_request(zuse_protocol::CheckoutChangeRequestStatus {
                    error: None,
                    checkout_id: source.checkout_id.clone(), device_id: chat.device_id.clone(), cwd: source.repo_root.clone(), branch: source.branch.clone(), updated_at: chrono::Utc::now(),
                    change_request: Some(zuse_protocol::ChangeRequestSummary { provider: "github".into(), number: 412 + ix as u64, title: chat.title.clone().unwrap(), url: "https://github.com/opcodehq/zuse/pull/412".into(), state: zuse_protocol::ChangeRequestState::Open, base_ref: "main".into(), head_ref: source.branch.clone(), is_draft: false, review_decision: Default::default(), }),
                });
            }
            if by_project {
                s.spaces[0].repository_id = Some("github.com/example/fieldnotes".into());
                s.spaces.push(serde_json::from_value(serde_json::json!({"id":"fieldnotes-remote","deviceId":"remote","path":"/projects/fieldnotes","repositoryId":"github.com/example/fieldnotes","createdAt":chrono::Utc::now()})).unwrap());
                for ix in [3, 7] {
                    s.chats[ix].space_id = Some("fieldnotes-remote".into());
                }
            }
            s.chats[4].last_message_at = Some(chrono::Utc::now());
            s.chats[8].archived = true;
            // One thread of each kind that shows a mark.
            let now = chrono::Utc::now().to_rfc3339();
            for (ix, status) in [(3, "working"), (6, "awaitingInput"), (9, "errored")] {
                let chat = &s.chats[ix];
                s.sessions.push(serde_json::from_value(serde_json::json!({"chatId":chat.id,"deviceId":chat.device_id,"status":status,"startedAt":now,"updatedAt":now,"runningSubagents":0,"backgroundTasks":[]})).unwrap());
            }
            s
        });
        let boot = EngineBootConfig { target: None,  data_dir: data, ipc_port: 0, edge_url: String::new(), edge_token: None, org_id: None, workos_client_id: None, default_harness: HarnessId::ClaudeCode };
        // ZUSE_SIDEBAR_WINDOW=WIDTHxHEIGHT resizes the window, e.g. `480x800` for the narrow dialog.
        let (width, height) = std::env::var("ZUSE_SIDEBAR_WINDOW").ok()
            .and_then(|v| { let (w, h) = v.split_once('x')?; Some((w.parse().ok()?, h.parse().ok()?)) })
            .unwrap_or((1100.0, 800.0));
        let _window = cx.open_window(WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(gpui::point(px(12.),px(30.)), size(px(width),px(height))))),
            titlebar: Some(gpui::TitlebarOptions { title: None, appears_transparent: true, traffic_light_position: Some(gpui::point(px(14.),px(14.))) }),
            app_owns_titlebar_drag: true,
            // Same backdrop as the app window, or the frosted surface has nothing to blur.
            window_background: theme::Theme::of(cx).window_background_appearance(),
            ..Default::default()
        }, |_, cx| cx.new(|cx| {
            let mut shell = shell::Shell::new(state.clone(), boot, cx);
            #[cfg(feature = "appshots-fixture")]
            if let Ok(count) = std::env::var("ZUSE_SIDEBAR_CONNECTED") {
                for (device, name) in [("remote", "Build server"), ("studio", "Studio Mac"), ("windows", "Windows PC")].into_iter().take(count.parse().unwrap_or(1)) {
                    shell.fixture_connected_sidebar(device, name, cx);
                }
            }
            if let Ok(status) = std::env::var("ZUSE_SIDEBAR_KEEP_AWAKE") {
                shell.fixture_keep_awake(serde_json::from_str(&status).unwrap(), cx);
            }
            // ZUSE_SIDEBAR_WHATS_NEW opens the release notes dialog; a number picks a release (0 = newest).
            match std::env::var("ZUSE_SIDEBAR_WHATS_NEW").ok().map(|v| v.parse::<usize>()) {
                Some(Ok(index)) => shell.show_whats_new_at(index, cx),
                Some(Err(_)) => shell.show_whats_new(cx),
                None => {}
            }
            // ZUSE_SIDEBAR_TOUR=<step>[,cloud] shows a step of the guided tour;
            // `cloud` first opens the setup chat onboarding opens after paying.
            if let Ok(tour) = std::env::var("ZUSE_SIDEBAR_TOUR") {
                let (index, cloud) = match tour.split_once(',') {
                    Some((index, flavor)) => (index.parse().unwrap_or(0), flavor == "cloud"),
                    None => (tour.parse().unwrap_or(0), false),
                };
                if cloud {
                    shell.fixture_setup_chat(cx);
                }
                shell.fixture_tour(cloud, index, cx);
            }
            // ZUSE_SIDEBAR_ROUTE runs a review route, e.g. `main:tray-background-open`.
            #[cfg(feature = "browser-fixture")]
            if let Ok(route) = std::env::var("ZUSE_SIDEBAR_ROUTE") { shell.fixture_review_route(&route, cx); }
            shell
        })).unwrap();
        appearance::reapply_window_background(cx);
        state.update(cx, |_, cx| cx.notify());
        cx.activate(true);
        // Xvfb's frame loop can stay idle: with `browser-fixture` (gpui/bench),
        // keep presenting the scene so an external capture sees real pixels.
        #[cfg(feature = "browser-fixture")]
        {
            let window = gpui::AnyWindowHandle::from(_window);
            cx.spawn(async move |cx| loop {
                cx.background_executor().timer(std::time::Duration::from_millis(400)).await;
                let presented = window.update(cx, |_, w, cx| {
                    w.refresh();
                    let arena = w.draw(cx);
                    w.present_if_needed();
                    arena.clear();
                });
                if presented.is_err() { break; }
            }).detach();
        }
    });
    Ok(())
}
