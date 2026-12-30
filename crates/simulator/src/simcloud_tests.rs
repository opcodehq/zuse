use super::revyl_tests::{NoLocalTools, eventually, png, target};
use super::*;
use axum::{
    Router,
    body::Bytes,
    extract::{
        FromRequestParts, Request, State as AxumState,
        ws::{Message, WebSocketUpgrade},
    },
    http::{Method, StatusCode},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::sync::Mutex as StdMutex;

const IPHONE: &str = "simcloud:ios:iPhone@iOS 27";
const ANDROID: &str = "simcloud:android:Android phone@Android 17";

struct Server {
    base: String,
    http: StdMutex<Vec<(String, Value)>>,
    commands: StdMutex<Vec<Value>>,
    state: StdMutex<&'static str>,
}
impl Server {
    fn count(&self, call: &str) -> usize {
        let calls = self.http.lock().unwrap();
        calls.iter().filter(|(c, _)| c == call).count()
    }
    /// The phone's answer to one command, in the shape each platform really uses.
    fn answer(&self, android: bool, command: &Value) -> Value {
        self.commands.lock().unwrap().push(command.clone());
        let kind = command["type"].as_str().unwrap();
        let mut reply = json!({"id": command["id"], "type": format!("{kind}Result")});
        match (kind, android) {
            ("deviceInfo", _) => {
                reply["screenWidth"] = 402.into();
                reply["screenHeight"] = 874.into();
            }
            ("screenshot", false) => reply["base64"] = STANDARD.encode(png(1206, 2622)).into(),
            ("screenshot", true) => {
                let image = STANDARD.encode(png(1080, 2400));
                reply["payload"] = json!({"dataUri": format!("data:image/png;base64,{image}")});
            }
            ("typeText", _) => reply["error"] = "no text field has focus".into(),
            ("setText", _) => reply["error"] = json!({"code": "busy", "message": "try later"}),
            _ => {}
        }
        reply
    }
}
async fn handle(AxumState(server): AxumState<Arc<Server>>, request: Request) -> Response {
    let (mut parts, body) = request.into_parts();
    let path = parts.uri.path().to_owned();
    let authorization = parts.headers["authorization"].to_str().unwrap().to_owned();
    if let Some(device) = path.strip_prefix("/device/") {
        // Only the phone's own token reaches the phone, never the account key.
        assert_eq!(authorization, "Bearer phone-token");
        let android = device == "android/ws";
        let upgrade = WebSocketUpgrade::from_request_parts(&mut parts, &()).await;
        return upgrade.unwrap().on_upgrade(async move |mut socket| {
            while let Some(Ok(Message::Text(text))) = socket.recv().await {
                let command = serde_json::from_str(&text).unwrap();
                let unrelated = json!({"type": "appExit", "execId": "x"}).to_string();
                let answer = server.answer(android, &command).to_string();
                let _ = socket.send(Message::Text(unrelated.into())).await;
                let _ = socket.send(Message::Text(answer.into())).await;
            }
        });
    }
    assert_eq!(authorization, "Bearer key");
    let body: Bytes = axum::body::to_bytes(body, 1 << 20).await.unwrap();
    let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let call = format!("{} {path}", parts.method);
    server.http.lock().unwrap().push((call, body));
    if parts.method == Method::DELETE {
        return StatusCode::NO_CONTENT.into_response();
    }
    if path == "/api/v1/device_profiles" {
        return axum::Json(json!({
            "ios": {"models": ["iphone", "watch"], "osVersions": ["27"]},
            "android": {"models": ["phone"], "osVersions": ["17"]},
        }))
        .into_response();
    }
    let android = path.contains("android");
    let device = if android { "android" } else { "ios" };
    let mut status = json!({"state": *server.state.lock().unwrap()});
    if status["state"] == "ready" {
        status["apiUrl"] = format!("{}/device/{device}", server.base).into();
        status["token"] = "phone-token".into();
    } else if status["state"] == "terminated" {
        status["errorMessage"] = "no Mac had room".into();
    }
    axum::Json(json!({"metadata": {"id": "phone_1"}, "status": status})).into_response()
}
async fn serve() -> (Simulators, Arc<Server>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = Arc::new(Server {
        base: format!("http://{}", listener.local_addr().unwrap()),
        http: StdMutex::default(),
        commands: StdMutex::default(),
        state: StdMutex::new("ready"),
    });
    let app = Router::new().fallback(handle).with_state(server.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let simulators = Simulators::new(Arc::new(NoLocalTools), Toolchain::default())
        // Revyl is down throughout: one provider's outage must not hide the other's phones.
        .with_own_phones(Arc::new(zuse_revyl::Client::new(
            "http://127.0.0.1:1",
            "key",
        )))
        .with_own_phones(Arc::new(simcloud::Client::new(&server.base, "key")));
    simulators.configure("chat", true, true).await;
    (simulators, server)
}

#[tokio::test]
async fn a_phone_runs_on_the_provider_its_id_names_until_it_is_closed() {
    let (simulators, server) = serve().await;
    let state = simulators.state("chat").await;
    let ids: Vec<_> = state.devices.iter().map(|d| d.id.as_str()).collect();
    assert_eq!(ids, [IPHONE, ANDROID]);
    assert_eq!(
        state
            .cloud_error
            .as_deref()
            .map(|e| e.starts_with("Cloud phones are unavailable")),
        Some(true)
    );

    let iphone = target(IPHONE);
    simulators.open(&iphone, true).await.unwrap();
    simulators.open(&iphone, true).await.unwrap();
    assert_eq!(
        server.count("POST /v1/ios_instances"),
        1,
        "reopening reuses the phone"
    );
    simulators.screenshot(&iphone, true).await.unwrap();
    let tap = Input::Tap { x: 0.5, y: 1.0 };
    simulators.input(&iphone, tap.clone(), true).await.unwrap();
    let typed = Input::Text { text: "hi".into() };
    let refused = simulators.input(&iphone, typed.clone(), true).await;
    assert!(format!("{:#}", refused.unwrap_err()).contains("no text field has focus"));

    let android = target(ANDROID);
    simulators.open(&android, true).await.unwrap();
    simulators.input(&android, tap, true).await.unwrap();
    let refused = simulators.input(&android, typed, true).await;
    assert!(format!("{:#}", refused.unwrap_err()).contains("try later"));
    let commands = server.commands.lock().unwrap().clone();
    let taps: Vec<_> = commands.iter().filter(|c| c["type"] == "tap").collect();
    // iPhones take points and Android takes pixels.
    assert_eq!((&taps[0]["x"], &taps[0]["y"]), (&json!(201), &json!(873)));
    assert_eq!((&taps[1]["x"], &taps[1]["y"]), (&json!(540), &json!(2399)));

    simulators.close(&iphone, false, true).await.unwrap();
    simulators.close(&android, false, true).await.unwrap();
    assert_eq!(server.count("DELETE /v1/ios_instances/phone_1"), 1);
    assert_eq!(server.count("DELETE /v1/android_instances/phone_1"), 1);
}

#[tokio::test]
async fn failed_and_cancelled_starts_delete_their_phone() {
    let (simulators, server) = serve().await;
    *server.state.lock().unwrap() = "terminated";
    let error = simulators.open(&target(IPHONE), true).await.unwrap_err();
    assert!(format!("{error:#}").contains("no Mac had room"));
    eventually(|| server.count("DELETE /v1/ios_instances/phone_1") == 1).await;

    *server.state.lock().unwrap() = "creating";
    let pending = tokio::spawn({
        let simulators = simulators.clone();
        async move { simulators.open(&target(ANDROID), true).await }
    });
    eventually(|| server.count("GET /v1/android_instances/phone_1") > 0).await;
    pending.abort();
    eventually(|| server.count("DELETE /v1/android_instances/phone_1") == 1).await;
}
