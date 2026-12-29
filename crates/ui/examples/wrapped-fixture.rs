//! Wrapped in the real app, told by a real engine from a made-up year. The
//! sidebar card is there from late December to mid January; the command
//! palette opens the story at any time. `FIXTURE_STATE` picks `year` (the
//! default), `empty`, `loading` or `error`; `FIXTURE_THEME=light` the light
//! theme; `FIXTURE_SIZE=900x600` the window. Close the window to exit.
use chrono::{Datelike, NaiveDate};
use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};
use serde_json::json;
use std::sync::Arc;
use zuse_protocol::interns::InternAvatar;
use zuse_protocol::wrapped::{
    Day, InternFace, InternYear, LongestTurn, PullRequests, Spent, YEAR, Year, YearRequest,
};
use zuse_rpc::{RpcError, RpcReply, RpcService};
use zuse_ui::*;

const HOUR: u64 = 3_600_000;

fn port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// The engine, except that its year is made up.
struct MadeUp {
    engine: Arc<dyn RpcService>,
    state: String,
}

#[async_trait::async_trait]
impl RpcService for MadeUp {
    async fn handle(&self, method: &str, params: serde_json::Value) -> Result<RpcReply, RpcError> {
        if method != YEAR {
            return self.engine.handle(method, params).await;
        }
        let year = serde_json::from_value::<YearRequest>(params).unwrap().year;
        match self.state.as_str() {
            "empty" => RpcReply::value(&Year::default()),
            "loading" => std::future::pending().await,
            "error" => Err(RpcError::Failed("The usage database is locked.".into())),
            _ => RpcReply::value(&made_up(year)),
        }
    }
}

/// Quiet weekends, a holiday in August and a busy autumn.
fn made_up(year: i32) -> Year {
    let date = |month, day| NaiveDate::from_ymd_opt(year, month, day).unwrap();
    let busiest = date(10, 14);
    let days = date(2, 9)
        .iter_days()
        .take_while(|day| *day <= date(12, 28))
        .filter_map(|day| {
            let noise = day.ordinal() * 7919 % 11;
            let busy = [0, 2, 3, 4, 4, 5, 5, 1, 6, 8, 7, 3][day.month0() as usize];
            let turns = match day.weekday().number_from_monday() {
                _ if day == busiest => 38,
                6 | 7 if noise > 2 => 0,
                _ if noise == 0 => 0,
                _ => busy * (noise + 2) / 8,
            };
            let worked_ms = u64::from(turns) * (11 + u64::from(noise)) * 60_000;
            (turns > 0).then_some((day, Day { turns, worked_ms }))
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    let turns: u32 = days.values().map(|day| day.turns).sum();
    let share = |percent: u32| turns * percent / 100;
    let shares = |parts: [(&str, u32); 3]| {
        let rest = turns - share(parts[1].1) - share(parts[2].1);
        parts
            .iter()
            .enumerate()
            .map(|(at, (name, part))| ((*name).into(), if at == 0 { rest } else { share(*part) }))
            .collect()
    };
    let mut hours = [0; 24];
    for (hour, part) in [
        (9, 8),
        (10, 14),
        (11, 12),
        (14, 15),
        (15, 19),
        (16, 11),
        (21, 6),
    ] {
        hours[hour] = share(part);
    }
    hours[13] = turns - hours.iter().sum::<u32>();
    let intern = |id: &str, name: &str, mascot: &str, color: &str, percent| InternYear {
        id: id.into(),
        face: Some(InternFace {
            name: name.into(),
            avatar: InternAvatar {
                mascot: mascot.into(),
                color: color.into(),
            },
            image: None,
        }),
        turns: share(percent),
        worked_ms: u64::from(share(percent)) * 14 * 60_000,
    };
    Year {
        chats: turns / 6,
        hours,
        models: shares([
            ("Claude Opus 5.6", 0),
            ("GPT-6.3", 31),
            ("Claude Sonnet 5.6", 13),
        ]),
        spent: Spent {
            tokens: [38, 52, 71, 96, 118, 92, 60, 131, 186, 268, 402, 326].map(|m| m * 1_000_000),
            written: 48_000_000,
            cost: [
                ("Claude Opus 5.6", 1690.),
                ("GPT-6.3", 720.),
                ("Claude Sonnet 5.6", 230.),
            ]
            .map(|(model, cost)| (model.into(), cost))
            .into(),
            unpriced: false,
        },
        longest: Some(LongestTurn {
            worked_ms: 5 * HOUR + 2 * HOUR / 3,
            day: date(9, 22),
            model: Some("Claude Opus 5.6".into()),
        }),
        pull_requests: PullRequests {
            opened: 143,
            merged: Some(121),
        },
        interns: vec![
            intern("scout", "Scout", "hex", "teal", 12),
            intern("release", "Release", "ace", "coral", 8),
            intern("docs", "Docs", "bones", "violet", 5),
        ],
        days,
    }
}

fn main() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let runtime = zuse_engine::runtime()?;
    let core = runtime.block_on(async {
        zuse_engine::EngineCore::assemble(
            &temp.path().join("engine"),
            Arc::new(zuse_engine::HarnessRegistry::new()),
            zuse_protocol::HarnessId::ClaudeCode,
            None,
        )
    })?;
    let ipc_port = port();
    let engine = MadeUp {
        engine: core.rpc_service(),
        state: std::env::var("FIXTURE_STATE").unwrap_or_default(),
    };
    let _ipc = runtime.block_on(zuse_engine::serve_ipc(ipc_port, Arc::new(engine)))?;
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
    let chats = [
        "Speed up the search index",
        "Add a dark mode to the shop",
        "Fix the date picker on phones",
        "Write the release notes",
    ];
    let chats = chats
        .iter()
        .enumerate()
        .map(|(at, title)| {
            serde_json::from_value(json!({
                "id": format!("chat-{at}"), "deviceId": device, "title": title,
                "archived": false, "createdAt": chrono::Utc::now(),
                "config": {"harness": "claude-code", "model": "claude-opus-5-6",
                           "reasoning": null, "sandbox": "workspace-write"}
            }))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let (width, height) = std::env::var("FIXTURE_SIZE")
        .ok()
        .and_then(|value| {
            let (width, height) = value.split_once('x')?;
            Some((width.parse().ok()?, height.parse().ok()?))
        })
        .unwrap_or((1280., 860.));

    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx| {
            gpui_tokio::init(cx);
            gpui_base::init(cx);
            let mut settings = settings::UiSettings::default();
            settings.onboarding_completed = true;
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
            let light = std::env::var("FIXTURE_THEME").as_deref() == Ok("light");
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
                s.auth = Some(zuse_protocol::AuthState::SignedOut);
                s.connection = zuse_protocol::view::ConnectionStatus::Ready;
                s.workspace_scope = Some(zuse_protocol::WorkspaceScope::Development);
                s.local_device_id = Some(device.clone());
                s.devices = serde_json::from_value(json!([
                    {"id": device, "name": "This device", "platform": std::env::consts::OS, "lastSeenAt": null},
                    {"id": "attic", "name": "Attic", "platform": "linux", "lastSeenAt": "2026-01-01T00:00:00Z"},
                ]))
                .unwrap();
                s.chats = chats;
                s.auto_selected = true;
                s.chats_synced = true;
                s.spaces_synced = true;
                s.no_project = true;
                s
            });
            cx.open_window(
                WindowOptions {
                    window_background: theme::Theme::of(cx).window_background_appearance(),
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        gpui::point(px(0.), px(0.)),
                        size(px(width), px(height)),
                    ))),
                    ..Default::default()
                },
                |_, cx| cx.new(|cx| shell::Shell::new(state.clone(), boot, cx)),
            )
            .unwrap();
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            state.update(cx, |_, cx| cx.notify());
            cx.activate(true);
        });
    runtime.block_on(core.shutdown());
    Ok(())
}
