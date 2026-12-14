//! Connection dialog review fixture: one "connect an account" dialog in one
//! state, over the surface that opens it, with scripted Cloud answers.
//! Nothing here is a live account. Run under Xvfb and capture with
//! `FIXTURE_OUT=<file.png>`.
//!
//! `FIXTURE_SURFACE` picks the surface: `onboarding` (the AI subscriptions
//! step), `settings` (Cloud → Coding agents), `local` (adding a login for an
//! agent on this computer, with `FIXTURE_STATE` `browser`, `paste` or
//! `failed`), `plugins-browse` (the plugin catalog connecting in place,
//! `FIXTURE_STATE` `browse` or `key-error`) or `plugins-installed` (Settings →
//! Plugins with a row waiting for its sign-in and the Add menu open).
//! `FIXTURE_AGENT` picks the agent (`claude`, `codex`, `grok`,
//! `antigravity`). `FIXTURE_STATE` picks the state:
//! - agents: `requesting` (no answer yet), `code` (a device code), `expired`,
//!   `error`, `mismatch` (a different account signed in), `success`,
//!   `google` (Google's page is open and wants its code), `finishing`,
//!   `api-key` (the API key form) or `token` (the agent's default form).
//!
//! `FIXTURE_THEME=light` uses the light theme; `FIXTURE_WIDTH` and
//! `FIXTURE_HEIGHT` size the window.
use gpui::{
    App, AppContext, Bounds, Context, Entity, IntoElement, ParentElement, Render, Styled, Window,
    WindowBounds, WindowOptions, div, point, prelude::*, px, size,
};
use serde_json::{Value, json};
use std::{cell::Cell, rc::Rc};
use zuse_protocol::{
    HarnessId, cloud_computers::AgentId, cloud_connections::ConnectionMethod, methods,
};
use zuse_ui::icons;
use zuse_viewport::{
    cloud_repositories::{self, CloudPage, RepositoryPanel},
    onboarding::{LocalAgent, Onboarding},
    palette,
};

const OWNER: &str = "fixture-owner";
// The app's shell colours; `palette::rgb` maps them for the light theme.
const BG: u32 = 0x151515;
const TEXT: u32 = 0xe8e9e7;
const MUTED: u32 = 0xa4a8a3;

fn bound(data: Value) -> Value {
    json!({"accountId": OWNER, "organizationId": null, "data": data})
}

fn agent_id(name: &str) -> AgentId {
    match name {
        "claude" => AgentId::Claude,
        "grok" => AgentId::Grok,
        "antigravity" => AgentId::Antigravity,
        _ => AgentId::Codex,
    }
}

/// The sign-in operation the scripted Cloud reports for `state`.
fn operation(agent: &str, state: &str) -> Value {
    let (url, code) = match agent {
        "grok" => ("https://accounts.x.ai/device", "BNAT-8FX7"),
        "antigravity" => (
            "https://accounts.google.com/o/oauth2/v2/auth?client_id=fixture",
            "",
        ),
        _ => ("https://auth.openai.com/codex/device", "WDJB-MJHT"),
    };
    let (login, error, awaiting) = match state {
        "expired" => ("expired", None, false),
        "error" => ("error", None, false),
        "mismatch" => ("error", Some("auth_account_mismatch"), false),
        "success" => ("connected", None, false),
        "google" => ("authorizing", None, true),
        _ => ("authorizing", None, false),
    };
    json!({
        "operationId": "op-1", "connectionId": format!("{agent}-new"), "agent": agent,
        "state": login, "verificationUrl": url,
        "verificationCode": (!code.is_empty()).then_some(code),
        "expiresAt": 4_102_444_800_000_i64, "errorCode": error, "awaitingCode": awaiting,
    })
}

/// What the scripted Cloud answers.
fn cloud_reply(
    agent: &str,
    state: &str,
    signed_in: &Cell<bool>,
    method: &str,
) -> Option<Result<Value, String>> {
    Some(match method {
        methods::CLOUD_PROJECTS => Ok(bound(json!({"projects": []}))),
        methods::CLOUD_GITHUB => Ok(bound(json!({
            "configured": true, "canManageInstallations": true,
            "user": {"login": "you", "name": "You", "email": "you@example.com"},
            "installations": [], "repositories": [],
        }))),
        methods::CLOUD_AGENT_CONNECTIONS => {
            let connections = if signed_in.get() {
                vec![json!({
                    "connectionId": format!("{agent}-new"), "agent": agent,
                    "method": ConnectionMethod::login_for(agent_id(agent))
                        .unwrap_or(ConnectionMethod::DeviceCode),
                    "state": "connected", "accountLabel": "you@example.com",
                    "expiresAt": null, "version": 1,
                })]
            } else {
                vec![]
            };
            Ok(bound(json!({
                "connections": connections,
                "supportsDeviceReconnect": true,
                "supportsCredentialReconfiguration": true,
            })))
        }
        methods::CLOUD_AGENT_LOGIN | methods::CLOUD_AGENT_LOGIN_STATUS => {
            if state == "requesting" {
                return None;
            }
            if state == "success" {
                signed_in.set(true);
            }
            let state = if state == "finishing" { "code" } else { state };
            let mut op = operation(agent, state);
            if agent == "antigravity" && state != "google" {
                op["awaitingCode"] = json!(false);
            }
            Ok(bound(op))
        }
        _ => Err(format!("fixture has no answer for {method}")),
    })
}

struct Fixture {
    content: gpui::AnyView,
    overlay: Option<gpui::AnyView>,
}

impl Render for Fixture {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .font_family("Geist")
            .text_size(px(13.))
            .bg(palette::rgb(BG))
            .text_color(palette::rgb(TEXT))
            .child(self.content.clone())
            .children(self.overlay.clone())
    }
}

/// A Cloud panel answering from the script, already bound to the account.
fn panel(
    agent: String,
    state: String,
    window: &mut Window,
    cx: &mut Context<Fixture>,
) -> Entity<RepositoryPanel> {
    let panel = cx.new(|cx| RepositoryPanel::new(window, cx));
    let signed_in = Rc::new(Cell::new(false));
    cx.subscribe(
        &panel,
        move |_, panel, request: &cloud_repositories::Request, cx| {
            if let cloud_repositories::Request::Call { id, method, .. } = request
                && let Some(reply) = cloud_reply(&agent, &state, &signed_in, method)
            {
                let id = *id;
                panel.update(cx, |panel, cx| panel.receive(id, reply, cx));
            }
        },
    )
    .detach();
    panel.update(cx, |panel, cx| {
        panel.bind_owner(Some((OWNER.into(), None)), cx);
        panel.refresh(cx);
    });
    panel
}

/// Opens the agent's dialog in the state asked for.
fn open_agent(panel: &Entity<RepositoryPanel>, agent: &str, state: &str, cx: &mut App) {
    let id = agent_id(agent);
    panel.update(cx, |panel, cx| match state {
        "api-key" => panel.fixture_switch_agent_method(id, ConnectionMethod::ApiKey, cx),
        _ => panel.fixture_connect_agent(id, cx),
    });
}

fn build(window: &mut Window, cx: &mut Context<Fixture>) -> Fixture {
    let surface = std::env::var("FIXTURE_SURFACE").unwrap_or_else(|_| "onboarding".into());
    let agent = std::env::var("FIXTURE_AGENT").unwrap_or_else(|_| "codex".into());
    let state = std::env::var("FIXTURE_STATE").unwrap_or_else(|_| "code".into());
    match surface.as_str() {
        "plugins-browse" => {
            let app = cx.new(|_| zuse_ui::state::AppState::new());
            zuse_ui::settings::plugins::fixture_inline(app.clone(), &state, window, cx);
            let page = zuse_ui::settings::plugins::PluginsPage::shared(app, cx);
            Fixture {
                content: page.into(),
                overlay: None,
            }
        }
        "plugins-installed" => {
            let app = cx.new(|_| zuse_ui::state::AppState::new());
            zuse_ui::settings::plugins::fixture_inline(app.clone(), "installed", window, cx);
            let card = zuse_ui::settings::plugins::PluginsCard::shared(app, cx);
            let page = cx.new(|_| Framed("Plugins", card.into()));
            Fixture {
                content: page.into(),
                overlay: None,
            }
        }
        "local" => {
            let app = cx.new(|_| zuse_ui::state::AppState::new());
            let page = cx.new(|cx| {
                let mut page = zuse_ui::settings::accounts::AccountsPage::new(app, cx);
                page.fixture_login(&state, cx);
                page
            });
            Fixture {
                content: page.into(),
                overlay: None,
            }
        }
        "settings" => {
            let panel = panel(agent.clone(), state.clone(), window, cx);
            panel.update(cx, |panel, cx| panel.set_page(CloudPage::Agents, cx));
            open_agent(&panel, &agent, &state, cx);
            let page = cx.new(|_| SettingsPage(panel));
            Fixture {
                content: page.into(),
                overlay: None,
            }
        }
        _ => {
            let panel = panel(agent.clone(), state.clone(), window, cx);
            let onboarding = cx.new(|cx| Onboarding::new(true, window, cx));
            let signed_in =
                json!({"user": {"id": OWNER, "email": "you@example.com", "name": "Ada Lovelace"}});
            onboarding.update(cx, |view, cx| {
                view.set_account(&signed_in, cx);
                view.set_repositories(Some(panel.clone()), cx);
                view.set_local_agents(
                    Some(Ok(vec![LocalAgent {
                        harness: HarnessId::ClaudeCode,
                        name: "Claude Code".into(),
                        installed: true,
                        enabled: true,
                        signed_in: Some(true),
                    }])),
                    cx,
                );
                view.open_at(Some("agents"), cx);
            });
            open_agent(&panel, &agent, &state, cx);
            Fixture {
                content: onboarding.into(),
                overlay: None,
            }
        }
    }
}

/// A settings surface the way Settings frames it: sidebar and a titled column.
struct Framed(&'static str, gpui::AnyView);
impl Render for Framed {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .child(
                div()
                    .w(px(240.))
                    .h_full()
                    .bg(zuse_viewport::settings_style::frame_bg()),
            )
            .child(
                div().flex_1().h_full().child(
                    div()
                        .w(px(720.))
                        .mx_auto()
                        .pt(px(48.))
                        .flex()
                        .flex_col()
                        .gap(px(16.))
                        .child(
                            div()
                                .text_size(px(22.))
                                .text_color(palette::rgb(TEXT))
                                .child(self.0),
                        )
                        .child(self.1.clone()),
                ),
            )
    }
}

/// The Coding agents section the way Settings frames it.
struct SettingsPage(Entity<RepositoryPanel>);
impl Render for SettingsPage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("settings-page")
            .size_full()
            .flex()
            .child(
                div()
                    .w(px(240.))
                    .h_full()
                    .bg(zuse_viewport::settings_style::frame_bg()),
            )
            .child(
                div().flex_1().h_full().child(
                    div()
                        .w(px(720.))
                        .mx_auto()
                        .pt(px(48.))
                        .flex()
                        .flex_col()
                        .gap(px(16.))
                        .child(
                            div()
                                .text_size(px(22.))
                                .text_color(palette::rgb(TEXT))
                                .child("Cloud"),
                        )
                        .child(self.0.clone()),
                ),
            )
    }
}

fn main() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _enter = runtime.enter();
    let light = std::env::var("FIXTURE_THEME").as_deref() == Ok("light");
    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx: &mut App| {
            gpui_tokio::init(cx);
            zuse_viewport::initialize(cx);
            zuse_viewport::palette::set_light(light);
            // Settings' own views read the app theme and type scale.
            let prefs = zuse_ui::settings::UiSettings::default();
            let data = std::env::temp_dir().join("connect-fixture");
            zuse_ui::settings::init(prefs.clone(), data.clone(), cx);
            let fonts = zuse_ui::typography::register_fonts(cx);
            zuse_ui::typography::init(
                prefs.ui_font_family.clone(),
                prefs.ui_font_size,
                prefs.terminal_font_family.clone(),
                prefs.terminal_font_size,
                prefs.code_font_family.clone(),
                prefs.code_font_size,
                fonts,
                cx,
            );
            zuse_ui::theme::Theme::install(
                if light {
                    zuse_ui::theme::Appearance::Light
                } else {
                    zuse_ui::theme::Appearance::Dark
                },
                cx,
            );
            zuse_viewport::palette::set_light(light);
            let width: f32 = std::env::var("FIXTURE_WIDTH")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(1440.);
            let height: f32 = std::env::var("FIXTURE_HEIGHT")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(900.);
            let window = cx
                .open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            point(px(0.), px(0.)),
                            size(px(width), px(height)),
                        ))),
                        ..Default::default()
                    },
                    |window, cx| cx.new(|cx| build(window, cx)),
                )
                .unwrap();
            cx.activate(true);
            let out = std::env::var("FIXTURE_OUT").ok();
            cx.spawn(async move |cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(1500))
                    .await;
                let Some(out) = out else { return };
                let any: gpui::AnyWindowHandle = window.into();
                any.update(cx, |_, window, cx| {
                    window.draw(cx).clear();
                    window.present_if_needed();
                    match window.render_to_image() {
                        Ok(image) => image.save(&out).expect("save"),
                        Err(_) => {
                            let status = std::process::Command::new("import")
                                .args(["-window", "root", &out])
                                .status()
                                .expect("import");
                            assert!(status.success(), "X11 capture failed");
                        }
                    }
                })
                .unwrap();
                std::process::exit(0);
            })
            .detach();
        });
}
