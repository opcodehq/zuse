//! Onboarding review fixture: the shared onboarding alone in a window, with
//! scripted account, workspace and Cloud answers. Nothing here is a live
//! account. Run under Xvfb and capture with `FIXTURE_OUT=<file.png>`.
//!
//! `FIXTURE_STEP` picks the step: `sign-in`, `workspace`, `local-agents`,
//! `github`, `github-waiting`, `github-confirm`, `repositories`, `agents`, `agent-code`, `anywhere`, `plan`,
//! `plan-waiting`, `plan-slow`, `plan-error`, `plan-active`,
//! `base-computer`, `base-queued`, `base-ready`, `base-failed`,
//! `first-task`, or a teammate's Link your GitHub: `link-github`,
//! `link-github-waiting`, `link-github-linked` or `link-github-none`. `FIXTURE_BROWSER=1` shows the browser's version. `FIXTURE_THEME=light` uses the light theme;
//! `FIXTURE_WIDTH` and `FIXTURE_HEIGHT` size the window.
use gpui::{
    App, AppContext, Bounds, Context, Entity, IntoElement, ParentElement, Render, Styled, Window,
    WindowBounds, WindowOptions, div, point, px, size,
};
use serde_json::{Value, json};
use zuse_protocol::cloud_billing::plans;
use zuse_protocol::{HarnessId, cloud_computers::AgentId, methods};
use zuse_ui::icons;
use zuse_viewport::{
    cloud_repositories::{self, PlanCheckout, RepositoryPanel},
    onboarding::{LocalAgent, Onboarding, T3Threads},
    workspace_team::{self, TeamCard},
};

const OWNER: &str = "fixture-owner";

fn bound(data: Value) -> Value {
    json!({"accountId": OWNER, "organizationId": null, "data": data})
}

const REPOSITORIES: [(&str, bool); 8] = [
    ("opcodehq/zuse", true),
    ("opcodehq/zkit", true),
    ("opcodehq/web", true),
    ("opcodehq/design-tokens", false),
    ("swarajbachu/framezero", false),
    ("swarajbachu/userbubble", true),
    ("swarajbachu/spacekey", false),
    ("swarajbachu/www", false),
];

/// The workspace's connected repositories once GitHub is set up.
fn projects(step: &str) -> Value {
    if !step.starts_with("base") && !step.starts_with("plan") && !step.starts_with("link") {
        return json!([]);
    }
    json!(
        ["opcodehq/zuse", "opcodehq/web", "opcodehq/zkit"]
            .iter()
            .enumerate()
            .map(|(i, name)| json!({
                "projectId": format!("p{i}"), "repositoryIdentity": format!("github.com/{name}"),
                "repositoryUrl": format!("https://github.com/{name}"), "displayName": name,
                "defaultBranch": "main", "visibility": "private", "state": "ready",
                "activeBuilds": {}, "latestBuilds": {}, "createdAt": 10 - i, "updatedAt": 10
            }))
            .collect::<Vec<_>>()
    )
}

/// The machine settings: the base computer building with the repositories.
fn machine(step: &str) -> Value {
    let (state, phase, error) = match step {
        "base-queued" => ("queued", None, None),
        "base-ready" => ("ready", None, None),
        "base-failed" => ("failed", None, Some("user_image_setup_failed")),
        _ => ("building", Some("repositories"), None),
    };
    json!({
        "revision": 2, "recipe": {}, "createdAt": 1, "imageState": state,
        "imageError": error, "canEdit": true,
        "image": {"state": state, "phase": phase, "reason": "recipe", "recipeRevision": 2,
            "updatedAt": 1, "startedAt": 1}
    })
}

/// What the scripted Cloud answers for this step.
fn cloud_reply(step: &str, method: &str) -> Result<Value, String> {
    let connected = !matches!(
        step,
        "github" | "github-waiting" | "github-confirm" | "link-github" | "link-github-waiting"
    );
    match method {
        // A teammate's own GitHub: linked, reaching two of the workspace's
        // three repositories, or none of them.
        methods::CLOUD_GITHUB if step.starts_with("link-github-") && connected => {
            let reaches = if step == "link-github-none" {
                &[][..]
            } else {
                &["opcodehq/zuse", "opcodehq/web"][..]
            };
            Ok(bound(json!({
                "configured": true, "canManageInstallations": false,
                "user": {"login": "ada", "name": "Ada", "email": "ada@example.com"},
                "installations": if reaches.is_empty() { json!([]) } else { json!([{
                    "installationId": 101, "accountLogin": "opcodehq",
                    "accountType": "Organization", "repositorySelection": "all",
                    "suspended": false}]) },
                "repositories": reaches.iter().map(|name| json!({
                    "nameWithOwner": name, "description": null,
                    "sshUrl": format!("git@github.com:{name}.git"),
                    "httpsUrl": format!("https://github.com/{name}.git"),
                    "isPrivate": true, "defaultBranch": "main",
                    "updatedAt": "2026-12-10T12:00:00Z",
                })).collect::<Vec<_>>(),
            })))
        }
        methods::CLOUD_GITHUB if step.starts_with("link") => Ok(bound(json!({
            "configured": true, "canManageInstallations": false,
            "user": null, "installations": [], "repositories": []
        }))),
        methods::CLOUD_PROJECTS => Ok(bound(json!({"projects": projects(step)}))),
        methods::CLOUD_MACHINE => Ok(bound(machine(step))),
        methods::CLOUD_BILLING_ENTITLEMENTS => {
            let catalog = zuse_protocol::cloud_billing::plans::catalog(
                true,
                &|_| true,
                zuse_protocol::cloud_billing::plans::ENTERPRISE_CONTACT_FALLBACK,
            );
            let entitlements = if step.starts_with("base") || step == "plan-active" {
                json!([{"offerId": "cloud-starter-v1", "status": "active"}])
            } else {
                json!([])
            };
            Ok(bound(
                json!({"entitlements": entitlements, "catalog": catalog}),
            ))
        }
        methods::CLOUD_BILLING_SUMMARY => Err("no summary in this fixture".into()),
        methods::CLOUD_GITHUB if !connected => Ok(bound(json!({
            "configured": true, "canManageInstallations": true,
            "user": null, "installations": [], "repositories": []
        }))),
        methods::CLOUD_GITHUB => Ok(bound(json!({
            "configured": true, "canManageInstallations": true,
            "user": {"login": "you", "name": "You", "email": "you@example.com"},
            "installations": [{"installationId": 101, "accountLogin": "opcodehq",
                "accountType": "Organization", "repositorySelection": "all", "suspended": false}],
            "repositories": REPOSITORIES.iter().enumerate().map(|(i, (name, private))| json!({
                "nameWithOwner": name, "description": null,
                "sshUrl": format!("git@github.com:{name}.git"),
                "httpsUrl": format!("https://github.com/{name}.git"),
                "isPrivate": private, "defaultBranch": "main",
                "updatedAt": format!("2026-12-{:02}T12:00:00Z", 10 - i),
            })).collect::<Vec<_>>(),
        }))),
        methods::CLOUD_AGENT_CONNECTIONS => Ok(bound(
            json!({"connections": [], "supportsDeviceReconnect": true}),
        )),
        methods::CLOUD_AGENT_LOGIN | methods::CLOUD_AGENT_LOGIN_STATUS => Ok(bound(json!({
            "operationId": "op-1", "connectionId": "codex-new", "agent": "codex",
            "state": "authorizing", "verificationUrl": "https://example.com/device",
            "verificationCode": "WDJB-MJHT", "expiresAt": 4_102_444_800_000_i64, "errorCode": null
        }))),
        _ => Err(format!("fixture has no answer for {method}")),
    }
}

struct Fixture {
    onboarding: Entity<Onboarding>,
}

impl Render for Fixture {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .font_family("Geist")
            .text_size(px(13.))
            .child(self.onboarding.clone())
    }
}

fn build(step: String, window: &mut Window, cx: &mut Context<Fixture>) -> Fixture {
    let desktop = step != "anywhere" && std::env::var_os("FIXTURE_BROWSER").is_none();
    let onboarding = cx.new(|cx| Onboarding::new(desktop, window, cx));
    let signed_in =
        json!({"user": {"id": OWNER, "email": "you@example.com", "name": "Ada Lovelace"}});
    match step.as_str() {
        "sign-in" => {}
        "workspace" => {
            let team = cx.new(|cx| TeamCard::new(window, cx));
            cx.subscribe(&team, |_, team, request: &workspace_team::Request, cx| {
                let data = if request.method == methods::CLOUD_WORKSPACE_LIST {
                    json!({"workspaces": [], "available": true})
                } else {
                    json!({"invitations": []})
                };
                let id = request.id;
                team.update(cx, |card, cx| card.receive(id, Ok(bound(data)), cx));
            })
            .detach();
            team.update(cx, |card, cx| {
                card.set_owner(Some((OWNER.into(), None)), cx)
            });
            onboarding.update(cx, |view, cx| {
                view.set_team(Some(team.clone()), cx);
                view.set_account(&signed_in, cx);
            });
        }
        _ => {
            let panel = cx.new(|cx| RepositoryPanel::new(window, cx));
            let script = step.clone();
            cx.subscribe(
                &panel,
                move |_, panel, request: &cloud_repositories::Request, cx| {
                    if let cloud_repositories::Request::Call { id, method, .. } = request {
                        let (id, reply) = (*id, cloud_reply(&script, method));
                        panel.update(cx, |panel, cx| panel.receive(id, reply, cx));
                    }
                },
            )
            .detach();
            panel.update(cx, |panel, cx| {
                panel.bind_owner(Some((OWNER.into(), None)), cx);
                panel.refresh(cx);
            });
            let open = match step.as_str() {
                "github" | "github-waiting" | "github-confirm" | "repositories" => "repositories",
                "agents" | "agent-code" => "agents",
                s if s.starts_with("plan") => "plan",
                s if s.starts_with("base") => "base-computer",
                other => other,
            };
            if step.starts_with("link") {
                // A member of someone else's workspace, named "Opcode".
                let team = cx.new(|cx| TeamCard::new(window, cx));
                cx.subscribe(&team, |_, team, request: &workspace_team::Request, cx| {
                    let data = if request.method == methods::CLOUD_WORKSPACE_LIST {
                        json!({"workspaces": [{"id": "org-opcode", "name": "Opcode",
                            "role": "member"}], "available": true,
                            "selectedId": "org-opcode"})
                    } else {
                        json!({"invitations": [], "role": "member"})
                    };
                    let id = request.id;
                    let reply = json!({"accountId": OWNER, "organizationId": "org-opcode",
                        "data": data});
                    team.update(cx, |card, cx| card.receive(id, Ok(reply), cx));
                })
                .detach();
                team.update(cx, |card, cx| {
                    card.set_owner(Some((OWNER.into(), Some("org-opcode".into()))), cx)
                });
                onboarding.update(cx, |view, cx| view.set_team(Some(team), cx));
            }
            onboarding.update(cx, |view, cx| {
                view.set_account(&signed_in, cx);
                view.set_repositories(Some(panel.clone()), cx);
                let t3 = T3Threads {
                    summary: "8 threads in 1 project".into(),
                    imported: false,
                };
                view.set_t3_threads(Some(t3), cx);
                view.set_local_agents(
                    Some(Ok(vec![
                        LocalAgent {
                            harness: HarnessId::ClaudeCode,
                            name: "Claude Code".into(),
                            installed: true,
                            enabled: true,
                            signed_in: Some(true),
                        },
                        LocalAgent {
                            harness: HarnessId::Codex,
                            name: "Codex".into(),
                            installed: true,
                            enabled: false,
                            signed_in: Some(false),
                        },
                        LocalAgent {
                            harness: HarnessId::Cursor,
                            name: "Cursor".into(),
                            installed: false,
                            enabled: false,
                            signed_in: None,
                        },
                    ])),
                    cx,
                );
                if step.starts_with("link") {
                    view.fixture_link_github(cx);
                } else {
                    view.open_at(Some(open), cx);
                }
            });
            if step == "link-github-waiting" || step == "github-waiting" {
                panel.update(cx, |panel, cx| panel.fixture_github_waiting(cx));
            }
            if step == "github-confirm" {
                panel.update(cx, |panel, cx| panel.fixture_github_confirming(cx));
            }
            if step == "repositories" {
                panel.update(cx, |panel, cx| {
                    panel.fixture_choose("opcodehq/zuse", cx);
                    panel.fixture_choose("opcodehq/web", cx);
                });
            }
            let checkout = match step.as_str() {
                "plan-waiting" => Some(PlanCheckout::Waiting {
                    offer: plans::CLOUD_TRIAL_OFFER,
                    url: Some("https://checkout.example.test/c/fixture".into()),
                    polls: 4,
                }),
                "plan-slow" => Some(PlanCheckout::Waiting {
                    offer: plans::CLOUD_TRIAL_OFFER,
                    url: Some("https://checkout.example.test/c/fixture".into()),
                    polls: 200,
                }),
                "plan-error" => Some(PlanCheckout::Failed {
                    offer: plans::CLOUD_TRIAL_OFFER,
                    error: "The billing service didn't answer. Try again in a moment.".into(),
                }),
                "plan-active" => Some(PlanCheckout::Active),
                _ => None,
            };
            if let Some(state) = checkout {
                onboarding.update(cx, |view, cx| view.fixture_checkout(state, cx));
            }
            if step == "agent-code" {
                panel.update(cx, |panel, cx| {
                    panel.fixture_connect_agent(AgentId::Codex, cx)
                });
            }
        }
    }
    Fixture { onboarding }
}

fn main() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _enter = runtime.enter();
    let step = std::env::var("FIXTURE_STEP").unwrap_or_else(|_| "sign-in".into());
    let light = std::env::var("FIXTURE_THEME").as_deref() == Ok("light");
    gpui_platform::application()
        .with_assets(icons::Assets)
        .run(move |cx: &mut App| {
            gpui_tokio::init(cx);
            zuse_viewport::initialize(cx);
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
                    |window, cx| cx.new(|cx| build(step, window, cx)),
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
