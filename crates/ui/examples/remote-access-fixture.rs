//! Remote access review fixture: the real Shell and Settings → Devices over a
//! scripted engine. Nothing here touches a real network or Tailscale.
//! `FIXTURE_SCENE` picks the state: `missing`, `signin`, `on`, `request`,
//! `serve-problem`, or one of Zuse Relay's: `relay-off`, `relay-signin`,
//! `relay-soon`, `relay-on`, `relay-paused`, `relay-only`. `ZUSE_OPEN_ROUTE=settings/devices` opens the page;
//! `FIXTURE_CLICKS="x,y;x,y"` clicks window points before `FIXTURE_OUT` is saved.
use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, point, px, size};
use serde_json::{Value, json};
use std::sync::Arc;
use zuse_protocol::methods;
use zuse_rpc::{RpcError, RpcReply, RpcService};
use zuse_ui::*;

struct Engine {
    scene: String,
    relay_turned_on: std::sync::atomic::AtomicBool,
}

impl Engine {
    fn relay(&self) -> Value {
        let on = self
            .relay_turned_on
            .load(std::sync::atomic::Ordering::Relaxed)
            || matches!(
                self.scene.as_str(),
                "relay-on" | "relay-paused" | "relay-app" | "relay-apps"
            );
        let apps = matches!(self.scene.as_str(), "relay-app" | "relay-apps");
        let problem = match self.scene.as_str() {
            "relay-signin" => Some("signedOut"),
            "relay-soon" => Some("unavailable"),
            _ => None,
        };
        let midnight = chrono::Utc::now().timestamp_millis() / 86_400_000 * 86_400_000 + 86_400_000;
        json!({
            "running": on, "configured": on, "autoStart": on, "account": true,
            "origin": on.then_some("https://relay.example.com"),
            "connected": on, "sessions": usize::from(self.scene == "relay-on"),
            "appsOn": apps, "apps": apps.then_some("https://relay.example.com/apps/7c1e09b2f4d85a36c0e7"),
            "problem": problem,
            "pausedUntil": (self.scene == "relay-paused").then_some(midnight),
        })
    }
    fn direct(&self) -> Value {
        // A computer nothing can reach yet.
        if self.scene == "relay-only" {
            return json!({"running": false, "enabled": false, "routes": [], "hostOs": "macos"});
        }
        let tailnet_on = matches!(self.scene.as_str(), "on" | "request" | "serve-problem");
        let mut routes = vec![json!({"kind": "lan", "origin": "http://192.168.0.108:27657"})];
        if tailnet_on {
            routes.push(json!({"kind": "tailnet", "origin": "http://100.96.243.59:27657"}));
            if self.scene != "serve-problem" {
                routes.push(
                    json!({"kind": "tailnet", "origin": "https://studio-mac.tail1234.ts.net"}),
                );
            }
        }
        let state = match self.scene.as_str() {
            "missing" => "missing",
            "signin" => "signedOut",
            _ => "running",
        };
        json!({
            "running": true, "enabled": true, "port": 27657,
            "tailscaleAvailable": state == "running",
            "tailscaleState": state,
            "tailscaleLoginUrl": (state == "signedOut").then_some("https://login.tailscale.com/a/abc123"),
            "tailscaleName": (state == "running").then_some("studio-mac.tail1234.ts.net"),
            "hostOs": "macos",
            "tailscaleServe": tailnet_on,
            "tailscaleServeProblem": (self.scene == "serve-problem").then_some(
                "Turn on HTTPS certificates in your Tailscale admin console to open Zuse in a phone browser."),
            "lan": true, "tailnet": tailnet_on,
            "routes": routes,
            "browserOrigin": if self.scene == "serve-problem" || !tailnet_on { json!("https://192.168.0.108:27659") } else { json!("https://studio-mac.tail1234.ts.net") },
            "browserSelfSigned": self.scene == "serve-problem" || !tailnet_on,
            "error": null,
        })
    }
}

#[async_trait::async_trait]
impl RpcService for Engine {
    async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
        let now = chrono::Utc::now().timestamp() as u64;
        match method {
            methods::DIRECT_ACCESS_STATUS | methods::START_DIRECT_ACCESS => {
                RpcReply::value(&self.direct())
            }
            methods::TAILSCALE_STATUS
            | methods::START_TAILSCALE
            | methods::STOP_TAILSCALE
            | methods::LOGOUT_TAILSCALE => {
                let (enabled, state, auth_url, dns_name, ips) = match self.scene.as_str() {
                    "missing" => (false, "stopped", None, None, json!([])),
                    "signin" => (
                        true,
                        "needs_login",
                        Some("https://login.tailscale.com/a/abc123"),
                        None,
                        json!([]),
                    ),
                    _ => (
                        true,
                        "running",
                        None,
                        Some("studio-mac.tail1234.ts.net"),
                        json!(["100.96.243.59"]),
                    ),
                };
                RpcReply::value(&json!({
                    "supported": self.scene != "missing",
                    "enabled": enabled,
                    "state": state,
                    "authUrl": auth_url,
                    "dnsName": dns_name,
                    "ips": ips,
                    "loginName": (state == "running").then_some("swaraj@example.com"),
                    "tailnetName": (state == "running").then_some("tail1234.ts.net"),
                    "error": null,
                }))
            }
            methods::BROWSER_ACCESS_STATUS => {
                if self.scene == "mcp" {
                    RpcReply::value(&json!({
                        "running": true,
                        "managed": true,
                        "origin": "http://127.0.0.1:27656",
                        "listen": "127.0.0.1:27656",
                        "localHttp": true,
                        "error": null,
                    }))
                } else {
                    RpcReply::value(&json!({"running": false}))
                }
            }
            methods::START_BROWSER_ACCESS => RpcReply::value(&json!({
                "running": true,
                "managed": true,
                "origin": "http://127.0.0.1:27656",
                "listen": "127.0.0.1:27656",
                "localHttp": true,
                "error": null,
            })),
            methods::STOP_BROWSER_ACCESS => RpcReply::value(&json!({"running": false})),
            methods::WATCH_PAIR_REQUESTS if self.scene == "relay-app" => {
                let app = json!([{"kind": "app", "id": "a1", "name": "Claude", "code": "482 913", "returnsTo": "claude.ai", "canRun": true}]);
                Ok(RpcReply::Stream(Box::pin(futures::StreamExt::chain(
                    futures::stream::once(async move { app }),
                    futures::stream::pending(),
                ))))
            }
            "ManageMcpConnections" if params["action"] == "choices" => RpcReply::value(&json!([
                {"id": "fixture-local", "local": true, "projects": [{"id": "p1", "name": "storefront"}, {"id": "p2", "name": "billing-api"}, {"id": "p3", "path": "/home/sam/code/docs"}]},
                {"id": "d2", "name": "build-box", "local": false, "projects": [{"id": "p4", "name": "ml-pipeline"}]},
            ])),
            "ManageMcpConnections" => {
                if matches!(self.scene.as_str(), "mcp" | "relay-apps") {
                    RpcReply::value(&json!([
                        {"id": "g1", "name": "Claude Desktop", "projects": ["p1", "p2", "p3"], "execute": true, "expiresAt": now + 86_400 * 28, "resource": "http://127.0.0.1:27656/mcp"},
                        {"id": "g2", "name": "Cursor", "projects": ["p1"], "execute": false, "expiresAt": now + 86_400 * 14, "resource": "http://127.0.0.1:27656/mcp"},
                    ]))
                } else {
                    RpcReply::value(&json!([]))
                }
            }
            methods::RELAY_ACCESS_STATUS => RpcReply::value(&self.relay()),
            methods::START_RELAY_ACCESS => {
                self.relay_turned_on
                    .store(true, std::sync::atomic::Ordering::Relaxed);
                RpcReply::value(&self.relay())
            }
            methods::LIST_PAIRINGS => RpcReply::value(&json!([
                {"id": "p1", "label": "Swaraj's iPhone", "createdAt": now - 86_400 * 9, "expiresAt": null, "pairedAt": now - 86_400 * 9},
                {"id": "p2", "label": "MacBook Air · Tailscale", "createdAt": now - 86_400 * 2, "expiresAt": null, "pairedAt": now - 86_400 * 2},
            ])),
            methods::LIST_PAIR_REQUESTS if self.scene == "request" => RpcReply::value(&json!([
                {"id": "r1", "name": "Pixel 9", "platform": "android", "address": "100.71.20.4",
                 "code": "609 211", "account": "sam@example.com", "sameAccount": false},
            ])),
            methods::LIST_PAIR_REQUESTS => RpcReply::value(&json!([])),
            methods::DISCOVER_TAILNET_HOSTS if self.direct()["tailnet"] == true => {
                RpcReply::value(&json!({
                    "tailscale": "running",
                    "hosts": [
                        {"name": "build-box", "address": "100.88.1.9", "dnsName": "build-box.tail1234.ts.net", "os": "linux", "deviceId": "d2"},
                        {"name": "office-imac", "address": "100.90.4.2", "dnsName": "office-imac.tail1234.ts.net", "os": "macOS", "deviceId": "d3"},
                    ],
                }))
            }
            methods::DISCOVER_TAILNET_HOSTS => {
                RpcReply::value(&json!({"tailscale": "missing", "hosts": []}))
            }
            methods::ASK_TAILNET_HOST => RpcReply::value(
                &json!({"id": "a1", "code": "482 113", "status": "pending", "link": null}),
            ),
            methods::TAILNET_ASK_STATUS => RpcReply::value(&json!({"status": "pending"})),
            methods::CREATE_PAIRING => {
                let invitation = zuse_remote::Invitation::generate().unwrap();
                let fragment = invitation.fragment().unwrap();
                let alternates = if self.direct()["tailnet"] == true {
                    json!([
                        "http://100.96.243.59:27657",
                        "https://studio-mac.tail1234.ts.net"
                    ])
                } else {
                    json!([])
                };
                RpcReply::value(&json!({
                    "peer": {"id": "p3", "label": params["label"], "createdAt": now, "expiresAt": now + 600, "pairedAt": null},
                    "fragment": fragment, "origin": "http://192.168.0.108:27657",
                    "alternates": alternates, "browserOrigin": self.direct()["browserOrigin"], "browserSelfSigned": false,
                }))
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
    let scene = std::env::var("FIXTURE_SCENE").unwrap_or_else(|_| "on".into());
    let client = zuse_rpc::memory_client(Arc::new(Engine {
        scene,
        relay_turned_on: Default::default(),
    }));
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
        appearance::init(appearance::AppearanceMode::Dark, settings.theme_selection,
            settings.accent, settings.surface, cx);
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
            s.devices = vec![serde_json::from_value(json!({"id":"fixture-local","name":"Studio Mac","platform":"macos","lastSeenAt":null})).unwrap()];
            s.auto_selected = true;
            s.spaces_synced = true;
            s.chats_synced = true;
            s.apply_cloud_account(json!({"user": null, "orgId": null}));
            s.fixture_cloud_sidebar_catalog(client, &json!({}), &json!({}), cx);
            s
        });
        pair_alert::start(state.clone(), cx);
        let boot = EngineBootConfig { target: None, data_dir: data, ipc_port: 0, edge_url: String::new(),
            edge_token: None, org_id: None, workos_client_id: None, default_harness: HarnessId::Codex };
        let width: f32 = std::env::var("FIXTURE_WIDTH").ok().and_then(|v| v.parse().ok()).unwrap_or(1280.);
        let height: f32 = std::env::var("FIXTURE_HEIGHT").ok().and_then(|v| v.parse().ok()).unwrap_or(1100.);
        let window = cx.open_window(WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(point(px(0.), px(0.)), size(px(width), px(height))))),
            ..Default::default()
        }, |_, cx| cx.new(|cx| shell::Shell::new(state.clone(), boot, cx))).unwrap();
        state.update(cx, |_, cx| cx.notify());
        cx.activate(true);
        let out = std::env::var("FIXTURE_OUT").ok();
        cx.spawn(async move |cx| {
            let delay = std::env::var("FIXTURE_DELAY_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(4000);
            cx.background_executor().timer(std::time::Duration::from_millis(delay)).await;
            for point in std::env::var("FIXTURE_CLICKS").unwrap_or_default().split(';').filter(|p| !p.is_empty()) {
                let status = std::process::Command::new("python3").args(["-c", XTEST, point, &std::process::id().to_string()]).status().expect("click");
                assert!(status.success(), "click failed");
                cx.background_executor().timer(std::time::Duration::from_millis(1500)).await;
            }
            let Some(out) = out else { return };
            let any: gpui::AnyWindowHandle = window.into();
            any.update(cx, |_, window, cx| {
                window.refresh();
                window.draw(cx).clear();
                window.present_if_needed();
            }).unwrap();
            cx.background_executor().timer(std::time::Duration::from_millis(600)).await;
            let status = std::process::Command::new("python3")
                .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/examples/private-secrets-fixture/capture.py"))
                .arg(std::process::id().to_string())
                .arg(&out)
                .status()
                .expect("capture");
            assert!(status.success(), "capture failed");
            std::process::exit(0);
        }).detach();
    });
}

/// Clicks a window point through XTest.
const XTEST: &str = r#"
import ctypes as c,sys,time
x=c.CDLL('libX11.so.6');t=c.CDLL('libXtst.so.6')
x.XOpenDisplay.argtypes=[c.c_char_p];x.XOpenDisplay.restype=c.c_void_p;d=x.XOpenDisplay(None);assert d
x.XFlush.argtypes=[c.c_void_p];t.XTestFakeMotionEvent.argtypes=[c.c_void_p,c.c_int,c.c_int,c.c_int,c.c_ulong];t.XTestFakeButtonEvent.argtypes=[c.c_void_p,c.c_uint,c.c_int,c.c_ulong]
a,b=map(int,sys.argv[1].split(','))
W=c.c_ulong
x.XDefaultRootWindow.argtypes=[c.c_void_p];x.XDefaultRootWindow.restype=W
x.XInternAtom.argtypes=[c.c_void_p,c.c_char_p,c.c_int];x.XInternAtom.restype=W
x.XQueryTree.argtypes=[c.c_void_p,W,c.POINTER(W),c.POINTER(W),c.POINTER(c.POINTER(W)),c.POINTER(c.c_uint)]
x.XGetWindowProperty.argtypes=[c.c_void_p,W,W,c.c_long,c.c_long,c.c_int,W,c.POINTER(W),c.POINTER(c.c_int),c.POINTER(W),c.POINTER(W),c.POINTER(c.c_void_p)]
x.XTranslateCoordinates.argtypes=[c.c_void_p,W,W,c.c_int,c.c_int,c.POINTER(c.c_int),c.POINTER(c.c_int),c.POINTER(W)]
root=x.XDefaultRootWindow(d);atom=x.XInternAtom(d,b"_NET_WM_PID",1);pid=int(sys.argv[2])
def find(w):
    at,f,n,l,data=W(),c.c_int(),W(),W(),c.c_void_p()
    x.XGetWindowProperty(d,w,atom,0,1,0,0,c.byref(at),c.byref(f),c.byref(n),c.byref(l),c.byref(data))
    if data and n.value and f.value==32 and c.cast(data,c.POINTER(W))[0]==pid: return w
    r,p,ch,cnt=W(),W(),c.POINTER(W)(),c.c_uint()
    x.XQueryTree(d,w,c.byref(r),c.byref(p),c.byref(ch),c.byref(cnt))
    for i in range(cnt.value):
        got=find(ch[i])
        if got: return got
win=find(root);ox,oy,child=c.c_int(),c.c_int(),W()
x.XTranslateCoordinates(d,win,root,0,0,c.byref(ox),c.byref(oy),c.byref(child))
a+=ox.value;b+=oy.value
t.XTestFakeMotionEvent(d,-1,a,b,0);x.XFlush(d);time.sleep(.3)
t.XTestFakeButtonEvent(d,1,1,0);t.XTestFakeButtonEvent(d,1,0,0);x.XFlush(d)
"#;
