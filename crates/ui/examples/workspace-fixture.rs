//! Workspace review fixture: the workspace settings page, the sidebar
//! switcher and onboarding's workspace steps, with scripted account and
//! workspace answers. Nothing here is a live account. Run under Xvfb and
//! capture with `FIXTURE_OUT=<file.png>`.
//!
//! `FIXTURE_STATE` picks what is shown (see `STATES` below);
//! `FIXTURE_THEME=light` uses the light theme; `FIXTURE_WIDTH` and
//! `FIXTURE_HEIGHT` size the window.
use gpui::{
    App, AppContext, Bounds, Context, Entity, FontWeight, IntoElement, ParentElement, Render,
    Styled, Window, WindowBounds, WindowOptions, div, point, prelude::*, px, size,
};
use serde_json::{Value, json};
use zuse_protocol::methods;
use zuse_ui::icons;
use zuse_viewport::{
    onboarding::Onboarding,
    palette::rgb,
    settings_style as s,
    workspace_team::{self, AccountMenu, TeamCard},
};

// The app shell's dark-theme colours; `rgb` maps them for the light theme.
const BG: u32 = 0x151515;
const BORDER: u32 = 0x1f211f;
const TEXT: u32 = 0xe8e9e7;
const MUTED: u32 = 0xa4a8a3;

const ACCOUNT: &str = "user-ada";
const ACME: &str = "org-acme";

/// Every state the fixture can show.
pub const STATES: &[&str] = &[
    "owner",
    "solo",
    "member",
    "none",
    "none-invited",
    "unavailable",
    "loading",
    "error",
    "signed-out",
    "switcher",
    "switcher-invites",
    "switcher-legacy",
    "create",
    "invite",
    "invite-sent",
    "role-menu",
    "remove",
    "leave",
    "delete",
    "welcome-joined",
    "welcome-created",
    "join-error",
    "onboarding-join",
    "onboarding-create",
    "onboarding-invite",
    "onboarding-invite-sent",
    "onboarding-joined",
];

fn member(id: &str, name: &str, email: &str, role: &str) -> Value {
    json!({"id": id, "userId": format!("u-{id}"), "displayName": name, "email": email,
        "status": "active", "role": role})
}

struct Script {
    state: String,
}

impl Script {
    fn org(&self) -> Option<&'static str> {
        match self.state.as_str() {
            "none" | "none-invited" | "unavailable" | "onboarding-join" | "onboarding-create"
            | "switcher-legacy" | "join-error" | "onboarding-joined" => None,
            _ => Some(ACME),
        }
    }
    fn role(&self) -> &'static str {
        if self.state == "member" || self.state == "welcome-joined" || self.state == "leave" {
            "member"
        } else {
            "owner"
        }
    }
    fn solo(&self) -> bool {
        matches!(
            self.state.as_str(),
            "solo"
                | "welcome-created"
                | "onboarding-invite"
                | "onboarding-invite-sent"
                | "invite"
                | "invite-sent"
        )
    }
    fn invited(&self) -> bool {
        matches!(
            self.state.as_str(),
            "none-invited"
                | "switcher-invites"
                | "onboarding-join"
                | "join-error"
                | "onboarding-joined"
        )
    }
    fn workspaces(&self) -> Value {
        let mut rows = vec![];
        if self.state == "switcher-legacy" {
            rows.push(json!({"id":"personal","legacy":true,"role":"owner","name":null}));
        }
        if !matches!(
            self.state.as_str(),
            "none"
                | "none-invited"
                | "unavailable"
                | "onboarding-join"
                | "onboarding-create"
                | "join-error"
                | "onboarding-joined"
        ) {
            rows.push(
                json!({"id": ACME, "name": "Acme Robotics", "role": self.role(),
                "membershipId": "m-ada"}),
            );
            rows.push(
                json!({"id": "org-side", "name": "Weekend Projects", "role": "owner",
                "membershipId": "m-side"}),
            );
        }
        json!({"workspaces": rows, "available": self.state != "unavailable"})
    }
    fn team(&self) -> Value {
        let mut members = vec![member("m-ada", "Ada Lovelace", "ada@acme.dev", self.role())];
        let mut invitations = vec![];
        if !self.solo() {
            members.push(member("m-grace", "Grace Hopper", "grace@acme.dev", "admin"));
            members.push(member(
                "m-linus",
                "Linus Park",
                "linus@acme.dev",
                "developer",
            ));
            members.push(member("m-mae", "", "mae.jemison@acme.dev", "member"));
            invitations.push(
                json!({"id":"inv-alan","email":"alan@acme.dev","state":"pending",
                "expiresAt":"2026-12-20T12:00:00Z"}),
            );
            invitations.push(
                json!({"id":"inv-old","email":"kat@acme.dev","state":"expired",
                "expiresAt":"2026-12-01T12:00:00Z"}),
            );
        }
        if self.state == "invite-sent" {
            invitations.push(
                json!({"id":"inv-new-1","email":"grace@acme.dev","state":"pending",
                "expiresAt":"2026-12-20T12:00:00Z"}),
            );
            invitations.push(
                json!({"id":"inv-new-2","email":"linus@acme.dev","state":"pending",
                "expiresAt":"2026-12-20T12:00:00Z"}),
            );
        }
        let admin = matches!(self.role(), "owner" | "admin");
        json!({
            "billingRequired": false,
            "role": self.role(),
            "membershipId": "m-ada",
            "members": if admin { json!(members) } else { json!([]) },
            "invitations": if admin { json!(invitations) } else { json!([]) },
            "resources": if admin && !self.solo() { json!([{"resourceId":"vm-1","state":"ready",
                "createdAt": 1_765_000_000_000_i64, "providerCostMicros": 4_120_000}]) } else { json!([]) },
            "defaults": {"newChatSharing":"private","revision":1,"available":true},
        })
    }
    fn received(&self) -> Value {
        if !self.invited() {
            return json!({"invitations": []});
        }
        json!({"invitations": [
            {"id":"rinv-north","workspaceId":"org-north","workspaceName":"Northwind Labs",
                "inviterName":"Grace Hopper","role":"member","expiresAt":"2026-12-19T12:00:00Z"},
            {"id":"rinv-orbit","workspaceId":"org-orbit","workspaceName":"Orbit Studio",
                "inviterName":"Linus Park","role":"member","expiresAt":"2026-12-18T12:00:00Z"},
        ]})
    }
    /// The scripted reply, `None` to leave the request waiting.
    fn reply(&self, method: &str, params: &Value) -> Option<Result<Value, String>> {
        if self.state == "loading" {
            return None;
        }
        // Answers for whichever workspace the card is in now.
        let org = params["expectedOrganizationId"].clone();
        let bound =
            |data: Value| Ok(json!({"accountId": ACCOUNT, "organizationId": org, "data": data}));
        Some(match method {
            methods::CLOUD_WORKSPACE_LIST if self.state == "error" => {
                Err("Cloud service is unavailable. Try again.".into())
            }
            methods::CLOUD_WORKSPACE_LIST => bound(self.workspaces()),
            methods::CLOUD_WORKSPACE_TEAM => bound(self.team()),
            methods::CLOUD_WORKSPACE_INVITATIONS_RECEIVED => bound(self.received()),
            methods::CLOUD_WORKSPACE_INVITATION_ACCEPT if self.state == "join-error" => {
                Err("This invitation is no longer available. Refresh invitations.".into())
            }
            methods::CLOUD_WORKSPACE_INVITATION_ACCEPT => bound(json!({
                "invitationId": params["invitationId"],
                "workspace": {"id": ACME, "name": "Acme Robotics", "role": "member", "membershipId": "m-ada"}
            })),
            methods::CLOUD_WORKSPACE_CREATE => bound(json!({
                "workspace": {"id": ACME, "name": params["name"], "role": "owner", "membershipId": "m-ada"}
            })),
            methods::CLOUD_WORKSPACE_INVITE => bound(json!({
                "invitation": {"id": format!("inv-{}", params["email"]), "email": params["email"], "state": "pending"}
            })),
            methods::CLOUD_WORKSPACE_MEMBER_UPDATE => bound(json!({
                "previewFingerprint": "fixture",
                "preview": {"seatBilling": false}
            })),
            methods::CLOUD_WORKSPACE_DELETION_REQUEST => bound(json!({
                "preview": {"retainedResources": 1}
            })),
            methods::SELECT_ORG => Ok(json!({})),
            other => Err(format!("fixture has no answer for {other}")),
        })
    }
}

struct Fixture {
    state: String,
    team: Entity<TeamCard>,
    onboarding: Option<Entity<Onboarding>>,
}

fn account_menu() -> AccountMenu {
    AccountMenu {
        identity: Some("Ada Lovelace".into()),
        email: Some("ada@acme.dev".into()),
        plan: Some((
            "Plan and billing".into(),
            std::rc::Rc::new(|_: &mut Window, _: &mut App| {}),
        )),
        stacked: false,
        upgrade: false,
    }
}

fn nav_row(label: &'static str, active: bool) -> impl IntoElement {
    div()
        .h(px(28.))
        .px(px(10.))
        .flex()
        .items_center()
        .rounded(px(6.))
        .text_size(px(12.))
        .text_color(rgb(if active { TEXT } else { MUTED }))
        .when(active, |row| row.bg(s::frame_bg()))
        .child(label)
}

impl Render for Fixture {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = div()
            .size_full()
            .font_family("Geist")
            .text_size(px(13.))
            .bg(rgb(BG))
            .text_color(rgb(TEXT));
        if let Some(onboarding) = &self.onboarding {
            return root.child(onboarding.clone());
        }
        let switcher = TeamCard::switcher(&self.team, account_menu(), cx);
        let sidebar = div()
            .w(px(240.))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(rgb(BORDER))
            .bg(s::sidebar_bg())
            .p(px(8.))
            .gap(px(2.))
            .child(
                div()
                    .px(px(10.))
                    .pt(px(8.))
                    .pb(px(6.))
                    .text_size(px(11.))
                    .text_color(rgb(MUTED))
                    .child("Settings"),
            )
            .child(nav_row("Workspace", true))
            .child(nav_row("General", false))
            .child(nav_row("Agents", false))
            .child(nav_row("Billing", false))
            .child(nav_row("Usage", false))
            .child(div().flex_1())
            .child(
                div()
                    .h(px(40.))
                    .flex()
                    .items_center()
                    .px(px(4.))
                    .child(switcher),
            );
        let content = div()
            .id("settings-content")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .p(px(24.))
            .child(
                div()
                    .w_full()
                    .max_w(px(768.))
                    .mx_auto()
                    .flex()
                    .flex_col()
                    .gap(px(20.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .border_b_1()
                            .border_color(rgb(BORDER))
                            .pb(px(16.))
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .line_height(px(28.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child("Workspace"),
                            )
                            .child(s::description_text(
                                "Members, roles and settings for the workspace you're in.",
                            )),
                    )
                    .child(self.team.clone()),
            );
        let _ = &self.state;
        root.flex().child(sidebar).child(content)
    }
}

fn build(state: String, window: &mut Window, cx: &mut Context<Fixture>) -> Fixture {
    let team = cx.new(|cx| TeamCard::new(window, cx));
    let script = std::rc::Rc::new(Script {
        state: state.clone(),
    });
    let replies = script.clone();
    cx.subscribe(
        &team,
        move |_, team, request: &workspace_team::Request, cx| {
            if request.id == 0 {
                return;
            }
            let Some(reply) = replies.reply(request.method, &request.params) else {
                return;
            };
            let id = request.id;
            let select = (request.method == methods::SELECT_ORG)
                .then(|| request.params["organizationId"].as_str().map(str::to_owned))
                .flatten();
            team.update(cx, |card, cx| {
                card.receive(id, reply, cx);
                // The host answers a selection by moving the account into it.
                if let Some(org) = select {
                    let org = (org != "personal").then_some(org);
                    card.set_owner(Some((ACCOUNT.into(), org)), cx);
                }
            });
        },
    )
    .detach();
    let onboarding_state = state.starts_with("onboarding-") || state == "join-error";
    team.update(cx, |card, cx| {
        card.set_account_name(Some("Ada Lovelace".into()), cx);
        if state != "signed-out" {
            card.set_owner(Some((ACCOUNT.into(), script.org().map(str::to_owned))), cx);
        }
    });
    let onboarding = onboarding_state.then(|| {
        let onboarding = cx.new(|cx| Onboarding::new(true, window, cx));
        let signed_in =
            json!({"user": {"id": ACCOUNT, "email": "ada@acme.dev", "name": "Ada Lovelace"}});
        onboarding.update(cx, |view, cx| {
            view.set_team(Some(team.clone()), cx);
            view.set_account(&signed_in, cx);
        });
        onboarding
    });
    Fixture {
        state,
        team,
        onboarding,
    }
}

/// Opens what the state shows once the scripted answers have landed.
fn stage(fixture: &Fixture, cx: &mut App) {
    let team = fixture.team.clone();
    let state = fixture.state.as_str();
    let show = |what: &str, cx: &mut App| team.update(cx, |card, cx| card.fixture_show(what, cx));
    match state {
        "switcher" | "switcher-invites" | "switcher-legacy" => show("switcher", cx),
        "create" => show("create", cx),
        "invite" | "invite-sent" => show("invite", cx),
        "role-menu" => show("role-menu:m-linus", cx),
        "remove" => show("remove:m-linus", cx),
        "leave" => show("leave", cx),
        "delete" => show("delete", cx),
        "welcome-joined" => show("welcome-joined", cx),
        "welcome-created" => show("welcome-created", cx),
        "join-error" => show("join:rinv-north", cx),
        "onboarding-create" => {}
        _ => {}
    }
    if let Some(onboarding) = &fixture.onboarding {
        match state {
            "onboarding-invite" | "onboarding-invite-sent" => {
                show("welcome-created", cx);
                onboarding.update(cx, |view, cx| {
                    view.open_at(Some(workspace_team::SETUP_STEP), cx)
                })
            }
            "onboarding-joined" => {
                onboarding.update(cx, |view, cx| view.fixture_join("rinv-north", cx))
            }
            _ => {}
        }
    }
    if state == "onboarding-invite" {
        show("draft:grace@acme.dev, linus@acme.dev, ", cx);
    }
    if state == "onboarding-invite-sent" {
        show(
            "send-quiet:grace@acme.dev, linus@acme.dev, mae@acme.dev",
            cx,
        );
    }
    if state == "invite" {
        show("draft:grace@acme.dev, linus@acme.dev, mae", cx);
    }
    if state == "invite-sent" {
        show("send:grace@acme.dev, linus@acme.dev", cx);
    }
}

fn main() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _enter = runtime.enter();
    let state = std::env::var("FIXTURE_STATE").unwrap_or_else(|_| "owner".into());
    assert!(STATES.contains(&state.as_str()), "unknown state {state}");
    let light = std::env::var("FIXTURE_THEME").as_deref() == Ok("light");
    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx: &mut App| {
            gpui_tokio::init(cx);
            zuse_viewport::initialize(cx);
            zuse_viewport::palette::set_light(light);
            let env = |key: &str, default: f32| -> f32 {
                std::env::var(key)
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(default)
            };
            let (width, height) = (env("FIXTURE_WIDTH", 1440.), env("FIXTURE_HEIGHT", 900.));
            let window = cx
                .open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            point(px(0.), px(0.)),
                            size(px(width), px(height)),
                        ))),
                        ..Default::default()
                    },
                    |window, cx| cx.new(|cx| build(state, window, cx)),
                )
                .unwrap();
            cx.activate(true);
            let out = std::env::var("FIXTURE_OUT").ok();
            cx.spawn(async move |cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(400))
                    .await;
                window
                    .update(cx, |fixture, _, cx| stage(fixture, cx))
                    .unwrap();
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(1100))
                    .await;
                let Some(out) = out else { return };
                let any: gpui::AnyWindowHandle = window.into();
                any.update(cx, |_, window, cx| {
                    window.draw(cx).clear(cx);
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
