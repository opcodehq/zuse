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

#[derive(Default)]
struct Cloud {
    calls: StdMutex<Vec<(String, String, Option<String>, Value)>>,
    polls: StdMutex<usize>,
    refuse: StdMutex<Option<&'static str>>,
    off: StdMutex<bool>,
}
async fn handle(
    AxumState(cloud): AxumState<Arc<Cloud>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    assert_eq!(headers["authorization"], "Bearer account-token");
    if *cloud.off.lock().unwrap() {
        return (
            StatusCode::NOT_FOUND,
            axum::Json(json!({"error":"not_found"})),
        )
            .into_response();
    }
    let path = uri.path().trim_start_matches("/v1/cloud/phones").to_owned();
    cloud.calls.lock().unwrap().push((
        method.to_string(),
        path.clone(),
        headers
            .get("x-zuse-workspace")
            .map(|v| v.to_str().unwrap().to_owned()),
        serde_json::from_slice(&body).unwrap_or(Value::Null),
    ));
    let reply = match (method.as_str(), path.as_str()) {
        ("GET", "/devices") => json!({"devices":[
            {"platform":"android","model":"Pixel 7","osVersion":"Android 14"},
            {"platform":"ios","model":"iPhone 16","osVersion":"iOS 26.2"}]}),
        ("POST", "") => match *cloud.refuse.lock().unwrap() {
            Some(code) => {
                return (StatusCode::FORBIDDEN, axum::Json(json!({ "error": code })))
                    .into_response();
            }
            None => json!({"phone":{"phoneId":"phone_1","state":"starting"}}),
        },
        ("GET", "/phone_1") => {
            let mut polls = cloud.polls.lock().unwrap();
            *polls += 1;
            if *polls < 3 {
                json!({"phone":{"phoneId":"phone_1","state":"starting"}})
            } else {
                json!({"phone":{"phoneId":"phone_1","state":"running","screenWidth":393,"screenHeight":852}})
            }
        }
        ("GET", "/phone_1/screenshot") => {
            let mut png = vec![0; 33];
            png[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
            png[12..16].copy_from_slice(b"IHDR");
            png[16..20].copy_from_slice(&1179u32.to_be_bytes());
            png[20..24].copy_from_slice(&2556u32.to_be_bytes());
            return png.into_response();
        }
        ("POST", p) if p.starts_with("/phone_1/actions/") => json!({"ok":true}),
        ("DELETE", "/phone_1") => json!({"phone":{"phoneId":"phone_1","state":"stopped"}}),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    axum::Json(reply).into_response()
}
struct Fixed(reqwest::Url);
#[async_trait::async_trait]
impl phones::Grants for Fixed {
    async fn grant(&self) -> Result<phones::Grant> {
        Ok(phones::Grant {
            base: self.0.clone(),
            token: "account-token".into(),
            organization: Some("org_1".into()),
        })
    }
}
async fn serve() -> (Simulators, Arc<Cloud>) {
    let cloud = Arc::new(Cloud::default());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1/cloud/phones", listener.local_addr().unwrap());
    let app = Router::new().fallback(handle).with_state(cloud.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let simulators = Simulators::new(
        Arc::new(super::revyl_tests::NoLocalTools),
        Toolchain::default(),
    );
    simulators.set_cloud_phones(Some(Arc::new(
        phones::CloudPhones::new(Arc::new(Fixed(base.parse().unwrap())))
            .polling(Duration::from_millis(5)),
    )));
    (simulators, cloud)
}
fn target(id: &str) -> Target {
    Target {
        chat_id: "chat".into(),
        device_id: id.into(),
    }
}

#[tokio::test]
async fn zuse_cloud_phones_start_drive_and_stop_for_the_signed_in_workspace() {
    let (simulators, cloud) = serve().await;
    simulators.configure("chat", true, true).await;
    let ids: Vec<_> = simulators
        .state("chat")
        .await
        .devices
        .into_iter()
        .filter(|d| d.cloud)
        .map(|d| d.id)
        .collect();
    assert_eq!(
        ids,
        [
            "revyl:ios:iPhone 16@iOS 26.2",
            "revyl:android:Pixel 7@Android 14"
        ]
    );
    let iphone = target("revyl:ios:iPhone 16@iOS 26.2");
    *cloud.refuse.lock().unwrap() = Some("cloud_phones_plan_required");
    let refused = simulators.open(&iphone, true).await.unwrap_err();
    assert_eq!(
        refused.to_string(),
        "Cloud phones need a paid Zuse cloud plan"
    );
    *cloud.refuse.lock().unwrap() = None;

    let device = simulators.open(&iphone, true).await.unwrap();
    assert!(device.booted && device.cloud);
    simulators.screenshot(&iphone, true).await.unwrap();
    simulators
        .input(&iphone, Input::Tap { x: 0.5, y: 0.5 }, true)
        .await
        .unwrap();
    simulators.input(&iphone, Input::Home, true).await.unwrap();
    simulators.close(&iphone, false, true).await.unwrap();

    let calls = cloud.calls.lock().unwrap().clone();
    assert!(
        calls
            .iter()
            .all(|(_, _, org, _)| org.as_deref() == Some("organization:org_1"))
    );
    let find = |method: &str, path: &str| {
        calls
            .iter()
            .filter(|(m, p, _, _)| m == method && p == path)
            .map(|(_, _, _, body)| body.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        find("POST", "").last().unwrap(),
        &json!({"chatId":"chat","platform":"ios","model":"iPhone 16","osVersion":"iOS 26.2"})
    );
    // Taps use the screen size in points the service reported.
    assert_eq!(
        find("POST", "/phone_1/actions/tap"),
        [json!({"x":196,"y":426})]
    );
    assert_eq!(find("POST", "/phone_1/actions/go_home"), [json!({})]);
    assert_eq!(find("DELETE", "/phone_1").len(), 1);
}

#[tokio::test]
async fn services_without_cloud_phones_list_none_quietly() {
    let (simulators, cloud) = serve().await;
    *cloud.off.lock().unwrap() = true;
    simulators.configure("chat", true, true).await;
    let state = simulators.state("chat").await;
    assert!(state.devices.iter().all(|d| !d.cloud));
    assert!(
        state
            .requirements
            .iter()
            .all(|r| !r.message.contains("cloud phones"))
    );
}
