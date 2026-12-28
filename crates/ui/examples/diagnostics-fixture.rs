//! Settings → Diagnostics over a scripted engine: the real Shell, made-up
//! processes. `FIXTURE_SCENE` picks the state: `busy` (the default), `idle`,
//! `loading`, `old` (an engine from before this page). `FIXTURE_EXPORT` picks
//! how sending to a collector goes: `off` (the default), `sent`, `failing`,
//! `environment`. `FIXTURE_LIGHT=1` draws it light. Open it with
//! `ZUSE_OPEN_ROUTE=settings/diagnostics`; it stays open until it is stopped.
use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, point, px, size};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use zuse_protocol::methods;
use zuse_protocol::telemetry::{Change, Problem, Sending, Telemetry, Tested};
use zuse_rpc::{RpcError, RpcReply, RpcService};
use zuse_ui::*;

struct Engine {
    scene: String,
    started: Instant,
    export: Mutex<Telemetry>,
}

/// A computer whose sending goes as `scene` says.
fn export(scene: &str) -> Telemetry {
    let sent = Sending::Sent {
        at: chrono::Utc::now().timestamp_millis(),
    };
    let on = Telemetry {
        enabled: true,
        endpoint: "https://otel.example.com".into(),
        has_headers: true,
        environment: None,
        sending: sent,
    };
    match scene {
        "sent" => on,
        "failing" => Telemetry {
            sending: Sending::Failing {
                problem: Problem::Refused { status: 401 },
            },
            ..on
        },
        "environment" => Telemetry {
            environment: Some("http://localhost:4318".into()),
            ..on
        },
        _ => Telemetry::default(),
    }
}

impl Engine {
    /// A use that moves over time, the same way in every picture.
    fn wave(&self, middle: f64, swing: f64, seconds: f64) -> f64 {
        let at = self.started.elapsed().as_secs_f64();
        let wave = (at / seconds).sin() * 0.7 + (at / seconds * 3.7).sin() * 0.3;
        (middle + swing * wave).max(0.0)
    }

    fn running(&self) -> Value {
        let item = |id: &str, parent: Option<&str>, kind: &str, name: &str, cpu: f64, mb: f64| {
            json!({"id": id, "parent": parent, "kind": kind, "name": name, "cpu": cpu,
                   "memoryBytes": (mb * 1e6) as u64})
        };
        let mut items = vec![item(
            "zuse",
            None,
            "zuse",
            "Zuse",
            self.wave(3.0, 2.0, 9.0),
            self.wave(410.0, 12.0, 60.0),
        )];
        if self.scene == "busy" {
            let chat = |mut item: Value, id: &str, title: &str| {
                item["chat"] = json!({"id": id, "title": title});
                item
            };
            let agent = |mut item: Value, id: &str| {
                item["agent"] = json!(id);
                item
            };
            let login = |item| chat(item, "c1", "Fix the sign-in redirect");
            let docs = |item| chat(item, "c2", "Write the release notes");
            let mut server = login(item(
                "process:31:1",
                Some("agent:c1"),
                "devServer",
                "Vite",
                self.wave(9.0, 8.0, 7.0),
                self.wave(236.0, 14.0, 40.0),
            ));
            server["port"] = json!(5173);
            items.extend([
                login(agent(
                    item(
                        "agent:c1",
                        None,
                        "agent",
                        "Claude Code",
                        self.wave(24.0, 20.0, 11.0),
                        self.wave(520.0, 60.0, 50.0),
                    ),
                    "claude-code",
                )),
                login(item(
                    "process:21:1",
                    Some("agent:c1"),
                    "tool",
                    "cargo test",
                    self.wave(420.0, 260.0, 23.0),
                    self.wave(2_600.0, 1_500.0, 31.0),
                )),
                login(item(
                    "process:22:1",
                    Some("agent:c1"),
                    "mcpServer",
                    "@acme/docs-mcp",
                    self.wave(0.6, 0.6, 13.0),
                    88.0,
                )),
                server,
                docs(agent(
                    item(
                        "agent:c2",
                        None,
                        "agent",
                        "Codex",
                        self.wave(9.0, 6.0, 17.0),
                        self.wave(248.0, 19.0, 40.0),
                    ),
                    "codex",
                )),
                docs(item(
                    "process:41:1",
                    Some("agent:c2"),
                    "tool",
                    "pnpm build",
                    self.wave(130.0, 120.0, 14.0),
                    self.wave(900.0, 300.0, 21.0),
                )),
                docs(item("terminal:t1", None, "terminal", "zsh", 0.0, 12.0)),
            ]);
        }
        json!({"measuredAt": chrono::Utc::now(), "processors": 12,
               "memoryTotalBytes": 34_359_738_368_u64, "items": items})
    }

    fn report(&self) -> Value {
        let fine = |id: &str, title: &str, detail: &str| json!({"id": id, "status": "fine", "title": title, "detail": detail});
        let mut checks = vec![
            fine("zuse", "Zuse", "0.31.0, up to date"),
            fine("engine", "Engine", "Running and answering"),
            fine("data-folder", "Data folder", "Can be read and written"),
            fine("disk-space", "Disk space", "214.0 GB free"),
            fine("agent-claude-code", "Claude Code", "2.1.286, signed in"),
            fine("git", "Git", "2.50.1"),
        ];
        if self.scene == "busy" {
            checks.insert(5, json!({"id": "agent-codex", "status": "problem", "title": "Codex",
                "detail": "Installed, but it didn't start or say its version.", "fix": "Install it again."}));
            checks.push(
                json!({"id": "github", "status": "warning", "title": "GitHub CLI",
                "detail": "2.74.0, not signed in", "fix": "Run `gh auth login`."}),
            );
        }
        json!({"version": "0.31.0", "os": "macos", "arch": "aarch64", "checks": checks})
    }
}

#[async_trait::async_trait]
impl RpcService for Engine {
    async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
        let ours = [
            methods::RUNNING_NOW,
            methods::RECENT_ERRORS,
            methods::EXAMINE,
            methods::STOP_RUNNING,
        ];
        if ours.contains(&method) {
            match self.scene.as_str() {
                "old" => return Err(RpcError::UnknownMethod(method.into())),
                "loading" => futures::future::pending().await,
                _ => {}
            }
        }
        match method {
            methods::RUNNING_NOW => RpcReply::value(&self.running()),
            methods::EXAMINE => RpcReply::value(&self.report()),
            methods::STOP_RUNNING
                if params["id"]
                    .as_str()
                    .is_some_and(|id| id.starts_with("agent:")) =>
            {
                RpcReply::value(&"endsRun")
            }
            methods::STOP_RUNNING => RpcReply::value(&"stopped"),
            methods::RECENT_ERRORS if self.scene == "busy" => {
                let ago = |minutes| chrono::Utc::now() - chrono::Duration::minutes(minutes);
                RpcReply::value(&json!([
                    {"at": ago(12), "chat": {"id": "c3", "title": "Speed up the image import"},
                     "message": "API Error: 529: Overloaded"},
                    {"at": ago(95), "chat": {"id": "c4", "title": "Add a dark theme"},
                     "message": "Codex stopped before it answered."},
                ]))
            }
            methods::RECENT_ERRORS => RpcReply::value(&json!([])),
            methods::GET_TELEMETRY_SETTINGS if self.scene != "old" => {
                RpcReply::value(&*self.export.lock().unwrap())
            }
            methods::SET_TELEMETRY_SETTINGS => {
                let change: Change = serde_json::from_value(params).unwrap();
                let mut saved = self.export.lock().unwrap();
                saved.enabled = change.enabled;
                saved.endpoint = change.endpoint;
                if let Some(headers) = change.headers {
                    saved.has_headers = !headers.is_empty();
                }
                saved.sending = if change.enabled {
                    Sending::Ready
                } else {
                    Sending::Off
                };
                RpcReply::value(&*saved)
            }
            methods::TEST_TELEMETRY => {
                let change: Change = serde_json::from_value(params).unwrap();
                let nobody = change.endpoint.contains("localhost");
                RpcReply::value(&Tested {
                    problem: nobody.then_some(Problem::Unreachable),
                })
            }
            methods::LIST_AGENT_ACCOUNTS => {
                RpcReply::value(&zuse_protocol::AgentAccountsSnapshot::default())
            }
            _ => Err(RpcError::Capability(format!("fixture.{method}"))),
        }
    }
}

fn main() {
    tracing_subscriber::fmt().with_env_filter("error").init();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let _enter = runtime.enter();
    let engine = Engine {
        scene: std::env::var("FIXTURE_SCENE").unwrap_or_else(|_| "busy".into()),
        started: Instant::now(),
        export: Mutex::new(export(&std::env::var("FIXTURE_EXPORT").unwrap_or_default())),
    };
    let client = zuse_rpc::memory_client(Arc::new(engine));
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().to_path_buf();
    gpui_platform::application().with_assets(icons::Assets).run(move |cx| {
        gpui_tokio::init(cx);
        gpui_base::init(cx);
        let settings = settings::UiSettings::default();
        settings::init(settings.clone(), data.clone(), cx);
        let fonts = typography::register_fonts(cx);
        typography::init(settings.ui_font_family.clone(), settings.ui_font_size,
            settings.terminal_font_family.clone(), settings.terminal_font_size,
            settings.code_font_family.clone(), settings.code_font_size, fonts, cx);
        theme_library::init(data.clone(), cx);
        let mode = match std::env::var_os("FIXTURE_LIGHT") {
            Some(_) => appearance::AppearanceMode::Light,
            None => appearance::AppearanceMode::Dark,
        };
        appearance::init(mode, settings.theme_selection, settings.accent, settings.surface, cx);
        history::init(settings.git_history_columns, settings.git_history_column_widths,
            settings.git_history_column_order, settings.git_history_author_display, cx);
        composer::init(cx, settings.composer_send_behavior);
        terminal::panel::init(cx);
        app_menus::init(cx);
        let state = cx.new(|cx| {
            let mut s = state::AppState::new();
            s.connection = zuse_protocol::view::ConnectionStatus::Ready;
            s.workspace_scope = Some(zuse_protocol::WorkspaceScope::Local);
            s.local_device_id = Some("fixture-local".into());
            s.devices = vec![serde_json::from_value(json!({"id": "fixture-local", "name": "Studio Mac", "platform": "macos", "lastSeenAt": null})).unwrap()];
            s.auto_selected = true;
            s.spaces_synced = true;
            s.chats_synced = true;
            s.apply_cloud_account(json!({"user": null, "orgId": null}));
            s.fixture_cloud_sidebar_catalog(client, &json!({}), &json!({}), cx);
            s
        });
        let boot = EngineBootConfig { target: None, data_dir: data, ipc_port: 0, edge_url: String::new(),
            edge_token: None, org_id: None, workos_client_id: None, default_harness: HarnessId::Codex };
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(1400.), px(900.)));
        cx.open_window(WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        }, |_, cx| cx.new(|cx| shell::Shell::new(state.clone(), boot, cx))).unwrap();
        state.update(cx, |_, cx| cx.notify());
        cx.activate(true);
    });
}
