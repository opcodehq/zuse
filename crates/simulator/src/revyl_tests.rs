use super::*;
use axum::{
    Router,
    body::Bytes,
    extract::State as AxumState,
    http::{HeaderMap, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::sync::Mutex as StdMutex;

const IPHONE: &str = "revyl:ios:iPhone 16@iOS 26.2";
const PIXEL: &str = "revyl:android:Pixel 7@Android 14";

#[derive(Default)]
struct Server {
    calls: StdMutex<Vec<(String, String, Value)>>,
    worker_polls: StdMutex<usize>,
    worker_status: StdMutex<Option<&'static str>>,
    start_error: StdMutex<Option<&'static str>>,
}
impl Server {
    fn calls(&self, method: &str, path: &str) -> Vec<Value> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, p, _)| m == method && p == path)
            .map(|(_, _, body)| body.clone())
            .collect()
    }
}
pub(crate) fn png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = vec![0; 33];
    bytes[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
    bytes[12..16].copy_from_slice(b"IHDR");
    bytes[16..20].copy_from_slice(&width.to_be_bytes());
    bytes[20..24].copy_from_slice(&height.to_be_bytes());
    bytes
}
async fn handle(
    AxumState(server): AxumState<Arc<Server>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if headers.get("authorization").and_then(|v| v.to_str().ok()) != Some("Bearer key") {
        return (StatusCode::UNAUTHORIZED, r#"{"detail":"bad key"}"#).into_response();
    }
    let path = uri.path().to_owned();
    let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
    server
        .calls
        .lock()
        .unwrap()
        .push((method.to_string(), path.clone(), body));
    let reply = match (method.as_str(), path.as_str()) {
        ("GET", "/api/v1/execution/device-targets") => json!({"platforms":{
            "ios":{"available_models":["iPhone 16"],"compatible_runtimes":{"iPhone 16":["iOS 26.2"]}},
            "android":{"available_models":["Pixel 7"],"compatible_runtimes":{"Pixel 7":["Android 14"]}}}}),
        ("POST", "/api/v1/execution/start_device") => match *server.start_error.lock().unwrap() {
            Some(error) => json!({"error":error,"billing_url":"https://app.revyl.ai/billing"}),
            None => json!({"workflow_run_id":"run-1","session_id":"sess-1","status":"queued"}),
        },
        ("GET", "/api/v1/execution/streaming/worker-connection/run-1") => {
            let mut polls = server.worker_polls.lock().unwrap();
            *polls += 1;
            let status = server
                .worker_status
                .lock()
                .unwrap()
                .unwrap_or(if *polls > 1 { "ready" } else { "not_ready" });
            json!({"status":status,"message":"worker crashed"})
        }
        ("GET", "/api/v1/execution/device-proxy/run-1/health") => {
            json!({"device_connected":true,"screen_width":393,"screen_height":852})
        }
        ("GET", "/api/v1/execution/device-proxy/run-1/screenshot") => {
            return png(1179, 2556).into_response();
        }
        ("POST", "/api/v1/execution/device-proxy/run-1/back") => {
            json!({"success":false,"error":"not supported"})
        }
        ("POST", p) if p.starts_with("/api/v1/execution/device-proxy/run-1/") => {
            json!({"success":true})
        }
        ("POST", "/api/v1/execution/device/sessions/sess-1/stop") => json!({"status":"stopping"}),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    axum::Json(reply).into_response()
}
/// No host toolchain, so the catalog holds only cloud phones whatever the machine has installed.
pub(crate) struct NoLocalTools;
#[async_trait::async_trait]
impl Runner for NoLocalTools {
    async fn run(&self, program: &str, _: &[String], _: Duration) -> Result<Vec<u8>> {
        bail!("{program} is not installed in this test")
    }
    async fn start(&self, program: &str, _: &[String]) -> Result<()> {
        bail!("{program} is not installed in this test")
    }
}
async fn serve() -> (Simulators, Arc<Server>) {
    let server = Arc::new(Server::default());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().fallback(handle).with_state(server.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let simulators = Simulators::new(Arc::new(NoLocalTools), Toolchain::default()).with_own_phones(
        Arc::new(zuse_revyl::Client::new(&base, "key").polling(Duration::from_millis(5))),
    );
    (simulators, server)
}
pub(crate) fn target(id: &str) -> Target {
    Target {
        chat_id: "chat".into(),
        device_id: id.into(),
    }
}
pub(crate) async fn eventually(check: impl Fn() -> bool) {
    for _ in 0..200 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("condition never held");
}

#[tokio::test]
async fn cloud_phones_join_the_catalog_only_for_enabled_chats() {
    let (simulators, server) = serve().await;
    assert!(simulators.state("chat").await.devices.is_empty());
    assert!(
        server
            .calls("GET", "/api/v1/execution/device-targets")
            .is_empty()
    );
    simulators.configure("chat", true, true).await;
    let state = simulators.state("chat").await;
    let cloud: Vec<_> = state.devices.iter().filter(|d| d.cloud).collect();
    assert_eq!(
        cloud.iter().map(|d| d.id.as_str()).collect::<Vec<_>>(),
        [IPHONE, PIXEL]
    );
    assert_eq!(cloud[0].runtime, "iOS 26.2 · Cloud");
    assert_eq!(
        phones::parse_id(IPHONE),
        Some((
            phones::Provider::Revyl,
            phones::Target {
                platform: Platform::Ios,
                model: "iPhone 16".into(),
                os_version: "iOS 26.2".into()
            }
        ))
    );
    simulators.state("chat").await;
    assert_eq!(
        server
            .calls("GET", "/api/v1/execution/device-targets")
            .len(),
        1,
        "the catalog is cached"
    );
}

#[tokio::test]
async fn an_agent_drives_a_cloud_phone_and_closing_it_stops_billing() {
    let (simulators, server) = serve().await;
    let iphone = target(IPHONE);
    assert!(
        simulators.open(&iphone, true).await.is_err(),
        "needs consent"
    );
    simulators.configure("chat", true, true).await;
    let device = simulators.open(&iphone, true).await.unwrap();
    assert!(device.booted && device.cloud);
    assert_eq!(
        server.calls("POST", "/api/v1/execution/start_device"),
        [
            json!({"platform":"ios","device_model":"iPhone 16","os_version":"iOS 26.2","idle_timeout_seconds":600})
        ]
    );
    assert_eq!(simulators.snapshot("chat").sessions.len(), 1);
    // Reopening the same session reuses its phone instead of starting another.
    simulators.open(&iphone, true).await.unwrap();
    assert_eq!(
        server.calls("POST", "/api/v1/execution/start_device").len(),
        1
    );

    let typed = simulators
        .input(&iphone, Input::Text { text: "hi".into() }, true)
        .await;
    assert!(
        typed
            .unwrap_err()
            .to_string()
            .contains("Tap the text field")
    );
    let frame = simulators.screenshot(&iphone, true).await.unwrap();
    assert_eq!((frame.width, frame.height), (1179, 2556));
    // iOS taps use the screen size in points, not screenshot pixels.
    simulators
        .input(&iphone, Input::Tap { x: 0.5, y: 1.0 }, true)
        .await
        .unwrap();
    assert_eq!(
        server.calls("POST", "/api/v1/execution/device-proxy/run-1/tap"),
        [json!({"x":196,"y":851})]
    );
    simulators
        .input(&iphone, Input::Text { text: "hi".into() }, true)
        .await
        .unwrap();
    assert_eq!(
        server.calls("POST", "/api/v1/execution/device-proxy/run-1/input"),
        [json!({"x":196,"y":851,"text":"hi","clear_first":false})]
    );
    simulators.input(&iphone, Input::Home, true).await.unwrap();
    assert_eq!(
        server
            .calls("POST", "/api/v1/execution/device-proxy/run-1/go_home")
            .len(),
        1
    );
    assert!(simulators.input(&iphone, Input::Back, true).await.is_err());
    assert!(
        simulators
            .input(&iphone, Input::Recents, true)
            .await
            .is_err()
    );

    assert!(
        simulators
            .install(&iphone, "http://example.com/app.zip", None, true)
            .await
            .is_err(),
        "builds come over https"
    );
    simulators
        .install(
            &iphone,
            "https://example.com/app.zip",
            Some("com.example.app"),
            true,
        )
        .await
        .unwrap();
    assert_eq!(
        server.calls("POST", "/api/v1/execution/device-proxy/run-1/install"),
        [json!({"app_url":"https://example.com/app.zip"})]
    );
    assert_eq!(
        server.calls("POST", "/api/v1/execution/device-proxy/run-1/launch"),
        [json!({"bundle_id":"com.example.app"})]
    );

    simulators.close(&iphone, false, true).await.unwrap();
    assert_eq!(
        server
            .calls("POST", "/api/v1/execution/device/sessions/sess-1/stop")
            .len(),
        1
    );
    assert!(simulators.snapshot("chat").sessions.is_empty());
    assert!(simulators.screenshot(&iphone, true).await.is_err());
}

#[tokio::test]
async fn revoking_device_support_stops_running_phones() {
    let (simulators, server) = serve().await;
    simulators.configure("chat", true, false).await;
    simulators.open(&target(PIXEL), false).await.unwrap();
    // Android taps use screenshot pixels and Back is supported (and reported as refused here).
    simulators
        .input(&target(PIXEL), Input::Tap { x: 1.0, y: 0.0 }, false)
        .await
        .unwrap();
    assert_eq!(
        server.calls("POST", "/api/v1/execution/device-proxy/run-1/tap"),
        [json!({"x":1178,"y":0})]
    );
    let back = simulators
        .input(&target(PIXEL), Input::Back, false)
        .await
        .unwrap_err();
    assert!(back.to_string().contains("not supported"));
    simulators.configure("chat", false, false).await;
    eventually(|| {
        server
            .calls("POST", "/api/v1/execution/device/sessions/sess-1/stop")
            .len()
            == 1
    })
    .await;
}

#[tokio::test]
async fn failed_starts_are_reported_and_never_left_running() {
    let (simulators, server) = serve().await;
    simulators.configure("chat", true, true).await;
    *server.start_error.lock().unwrap() = Some("Out of minutes");
    let error = simulators.open(&target(IPHONE), true).await.unwrap_err();
    assert!(format!("{error:#}").contains("Out of minutes"));
    assert!(format!("{error:#}").contains("billing"));

    *server.start_error.lock().unwrap() = None;
    *server.worker_status.lock().unwrap() = Some("failed");
    let error = simulators.open(&target(IPHONE), true).await.unwrap_err();
    assert!(format!("{error:#}").contains("worker crashed"));
    eventually(|| {
        server
            .calls("POST", "/api/v1/execution/device/sessions/sess-1/stop")
            .len()
            == 1
    })
    .await;
    assert!(simulators.snapshot("chat").sessions.is_empty());
    assert!(
        simulators
            .open(&target("revyl:ios:Unknown@iOS 1"), true)
            .await
            .is_err()
    );
}

#[test]
fn ios_taps_follow_rotation_and_android_taps_use_pixels() {
    let host: Arc<dyn phones::PhoneHost> =
        Arc::new(zuse_revyl::Client::new("http://127.0.0.1:1", "key"));
    let phone = |platform| phones::Phone {
        host: host.clone(),
        handle: phones::Handle {
            id: "run".into(),
            session: String::new(),
        },
        platform,
        screen: Some((393, 852)),
        frame: None,
        last_tap: None,
    };
    assert_eq!(
        phones::tap_point(&phone(Platform::Ios), (2556, 1179), 1.0, 1.0),
        (851, 392)
    );
    assert_eq!(
        phones::tap_point(&phone(Platform::Android), (1080, 2400), 0.5, 0.5),
        (540, 1200)
    );
    assert_eq!(phones::parse_id("revyl:web:x@y"), None);
    assert_eq!(phones::parse_id("android:Pixel_8"), None);
}

#[tokio::test]
async fn a_start_outlived_by_its_chat_session_is_stopped_and_frees_its_slot() {
    let (simulators, server) = serve().await;
    simulators.configure("chat", true, true).await;
    *server.worker_status.lock().unwrap() = Some("not_ready");
    let pending = tokio::spawn({
        let simulators = simulators.clone();
        async move { simulators.open(&target(IPHONE), false).await }
    });
    eventually(|| {
        !server
            .calls("POST", "/api/v1/execution/start_device")
            .is_empty()
    })
    .await;
    let second = simulators.open(&target(IPHONE), false).await.unwrap_err();
    assert!(second.to_string().contains("already starting"), "{second}");
    simulators.close_chat("chat").await;
    *server.worker_status.lock().unwrap() = Some("ready");
    let late = pending.await.unwrap().unwrap_err();
    assert!(late.to_string().contains("chat closed"), "{late}");
    eventually(|| {
        !server
            .calls("POST", "/api/v1/execution/device/sessions/sess-1/stop")
            .is_empty()
    })
    .await;
    assert!(simulators.open(&target(IPHONE), false).await.is_ok());
}

#[tokio::test]
async fn a_cancelled_start_stops_its_phone_and_frees_its_slot() {
    let (simulators, server) = serve().await;
    simulators.configure("chat", true, true).await;
    *server.worker_status.lock().unwrap() = Some("not_ready");
    let pending = tokio::spawn({
        let simulators = simulators.clone();
        async move { simulators.open(&target(IPHONE), false).await }
    });
    eventually(|| {
        !server
            .calls("POST", "/api/v1/execution/start_device")
            .is_empty()
    })
    .await;
    pending.abort();
    eventually(|| {
        !server
            .calls("POST", "/api/v1/execution/device/sessions/sess-1/stop")
            .is_empty()
    })
    .await;
    *server.worker_status.lock().unwrap() = Some("ready");
    assert!(simulators.open(&target(IPHONE), false).await.is_ok());
}
