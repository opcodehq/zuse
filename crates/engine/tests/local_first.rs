//! Local-first startup boundaries and captured synced-session behavior.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use futures::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::handshake::server::{
    Request as WsRequest, Response as WsResponse,
};
use zuse_engine::{Engine, EngineConfig, EngineInfo, HarnessId, WorkspaceScope};
use zuse_rpc::{memory_client, methods};

fn config(
    data_dir: &std::path::Path,
    edge_url: String,
    workos_client_id: Option<&str>,
    edge_token: Option<&str>,
) -> EngineConfig {
    EngineConfig {
        data_dir: data_dir.to_path_buf(),
        edge_url,
        edge_token: edge_token.map(str::to_string),
        ipc_port: 0,
        default_harness: HarnessId::Mock,
        org_id: None,
        workos_client_id: workos_client_id.map(str::to_string),
    }
}

struct DaemonEdge {
    url: String,
    offline: Arc<AtomicBool>,
    active: Arc<Mutex<HashMap<String, usize>>>,
    task: tokio::task::JoinHandle<()>,
}

impl DaemonEdge {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let active = Arc::new(Mutex::new(HashMap::new()));
        let offline = Arc::new(AtomicBool::new(false));
        let offline_for_task = offline.clone();
        let active_for_task = active.clone();
        let task = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                let active = active_for_task.clone();
                let offline = offline_for_task.clone();
                tokio::spawn(async move {
                    if !offline.load(Ordering::SeqCst) {
                        serve_daemon_edge(stream, active).await;
                    }
                });
            }
        });
        Self {
            url,
            offline,
            active,
            task,
        }
    }
}

impl Drop for DaemonEdge {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct ActiveSocket {
    active: Arc<Mutex<HashMap<String, usize>>>,
    path: String,
}

impl Drop for ActiveSocket {
    fn drop(&mut self) {
        let mut active = self.active.lock().unwrap();
        if let Some(count) = active.get_mut(&self.path) {
            *count -= 1;
            if *count == 0 {
                active.remove(&self.path);
            }
        }
    }
}

async fn serve_daemon_edge(
    mut stream: tokio::net::TcpStream,
    active: Arc<Mutex<HashMap<String, usize>>>,
) {
    let mut peeked = [0u8; 8192];
    let request_len = loop {
        let Ok(read) = stream.peek(&mut peeked).await else {
            return;
        };
        if read == 0 {
            return;
        }
        if peeked[..read].windows(4).any(|bytes| bytes == b"\r\n\r\n") {
            break read;
        }
        tokio::task::yield_now().await;
    };
    let headers = String::from_utf8_lossy(&peeked[..request_len]);
    if !headers
        .lines()
        .any(|line| line.eq_ignore_ascii_case("upgrade: websocket"))
    {
        let mut request = [0u8; 8192];
        let Ok(read) = stream.read(&mut request).await else {
            return;
        };
        let request = String::from_utf8_lossy(&request[..read]);
        let target = request
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .unwrap_or("");
        let body = if target.starts_with("/auth/refresh") {
            let claims = serde_json::json!({
                "exp": 4_102_444_800_u64,
                "org_id": "org_1"
            });
            let claims =
                base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims.to_string());
            serde_json::json!({
                "accessToken": format!("e30.{claims}.sig"),
                "refreshToken": "rotated-refresh"
            })
            .to_string()
        } else {
            r#"{"releases":[]}"#.to_string()
        };
        let response = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(response.as_bytes()).await;
        return;
    }

    let path = Arc::new(Mutex::new(String::new()));
    let captured = path.clone();
    let Ok(ws) = tokio_tungstenite::accept_hdr_async(
        stream,
        move |request: &WsRequest, response: WsResponse| {
            *captured.lock().unwrap() = request.uri().path().to_string();
            Ok(response)
        },
    )
    .await
    else {
        return;
    };
    let path = path.lock().unwrap().clone();
    *active.lock().unwrap().entry(path.clone()).or_default() += 1;
    let _active = ActiveSocket {
        active,
        path: path.clone(),
    };
    let (mut sink, mut source) = ws.split();
    while let Some(frame) = source.next().await {
        let Ok(frame) = frame else { return };
        if path.starts_with("/registry/")
            && let WsMessage::Text(text) = frame
        {
            if text == "ping" {
                if sink.send(WsMessage::Text("pong".into())).await.is_err() {
                    return;
                }
            } else if serde_json::from_str::<serde_json::Value>(&text)
                .ok()
                .and_then(|frame| {
                    frame
                        .get("t")
                        .and_then(|value| value.as_str())
                        .map(str::to_string)
                })
                .as_deref()
                == Some("hello")
            {
                let state = serde_json::json!({
                    "t": "state",
                    "seq": 0,
                    "full": true,
                    "gcFloor": 0,
                    "rows": [],
                    "presence": {}
                });
                if sink
                    .send(WsMessage::Text(state.to_string().into()))
                    .await
                    .is_err()
                {
                    return;
                }
            }
        }
    }
}

async fn wait_until(mut check: impl FnMut() -> bool, message: &str) {
    for _ in 0..500 {
        if check() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("{message}");
}

#[tokio::test]
async fn signed_out_workos_boot_serves_local_data_without_dev_identity() {
    let dir = tempfile::tempdir().unwrap();
    let config = config(
        dir.path(),
        "http://127.0.0.1:1".into(),
        Some("client_test"),
        None,
    );
    let auth = Engine::build_auth(&config).await;
    let scope = Engine::initial_workspace_scope(&auth);
    let profile = Engine::resolve_profile(&config, &auth, scope)
        .unwrap()
        .expect("local profile is ready without auth");

    assert_eq!(scope, WorkspaceScope::Local);
    let runtime = Engine::assemble_runtime(&config, auth, profile)
        .await
        .unwrap();
    let client = memory_client(runtime.core().rpc_service());
    let info: EngineInfo = client
        .call_as(methods::ENGINE_INFO, serde_json::json!({}))
        .await
        .unwrap();
    assert_eq!(info.workspace_scope, WorkspaceScope::Local);
    assert!(
        client
            .call(methods::LIST_HARNESSES, serde_json::json!({}))
            .await
            .unwrap()
            .as_array()
            .is_some_and(|items| !items.is_empty())
    );
    assert!(dir.path().join("profiles/local").is_dir());
    assert!(!dir.path().join("orgs/dev-org/dev-user").exists());
    assert!(runtime.core().links().is_none());
    runtime.shutdown().await;
}

#[tokio::test]
async fn serve_without_workos_keeps_signed_out_data_in_the_local_profile() {
    let dir = tempfile::tempdir().unwrap();
    let config = config(dir.path(), "http://127.0.0.1:1".into(), None, None);
    let auth = Engine::build_auth(&config).await;
    // `zuse serve` never sets a WorkOS client, so this is its real boot path.
    assert_eq!(
        Engine::initial_workspace_scope(&auth),
        WorkspaceScope::Development
    );
    let scope = Engine::serve_workspace_scope(&auth);
    let profile = Engine::resolve_profile(&config, &auth, scope)
        .unwrap()
        .expect("local profile is ready without auth");

    assert_eq!(scope, WorkspaceScope::Local);
    assert_eq!(profile.store_root(), dir.path().join("profiles/local"));
    let runtime = Engine::assemble_runtime(&config, auth, profile)
        .await
        .unwrap();
    assert!(dir.path().join("profiles/local").is_dir());
    assert!(!dir.path().join("orgs/dev-org/dev-user").exists());
    runtime.shutdown().await;
}

#[tokio::test]
async fn transient_refresh_failure_keeps_synced_recovery_supervisors_alive() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("session.json"),
        r#"{"refreshToken":"still-valid","user":{"id":"user_1","email":"u@example.com"},"orgId":"org_1"}"#,
    )
    .unwrap();
    let config = config(
        dir.path(),
        "http://127.0.0.1:1".into(),
        Some("client_test"),
        None,
    );
    let auth = Engine::build_auth(&config).await;
    let scope = Engine::initial_workspace_scope(&auth);
    let profile = Engine::resolve_profile(&config, &auth, scope)
        .unwrap()
        .expect("persisted org resolves while Edge is unavailable");

    let runtime = Engine::assemble_runtime(&config, auth.clone(), profile)
        .await
        .unwrap();

    assert_eq!(scope, WorkspaceScope::Synced);
    assert!(
        auth.state().is_signed_in(),
        "network errors are not revocation"
    );
    assert!(
        runtime.core().links().is_some(),
        "peer routing must recover without restarting the app"
    );
    assert!(
        runtime.core().updater().is_some(),
        "the Edge updater supervisor must survive an offline boot"
    );
    runtime.shutdown().await;
}

#[tokio::test]
async fn workspace_recovers_from_an_unreachable_edge_without_restarting() {
    let edge = DaemonEdge::start().await;
    edge.offline.store(true, Ordering::SeqCst);
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("session.json"),
        r#"{"refreshToken":"still-valid","user":{"id":"user_1","email":"u@example.com"},"orgId":"org_1"}"#,
    ).unwrap();
    let config = config(dir.path(), edge.url.clone(), Some("client_test"), None);
    let auth = Engine::build_auth(&config).await;
    let scope = Engine::initial_workspace_scope(&auth);
    let profile = Engine::resolve_profile(&config, &auth, scope)
        .unwrap()
        .unwrap();
    let runtime = Engine::assemble_runtime(&config, auth.clone(), profile)
        .await
        .unwrap();
    let refresh_loop = auth.spawn_refresh_loop();
    assert!(matches!(
        auth.access_token().await,
        Err(zuse_rpc::TokenError::TemporarilyUnavailable(_))
    ));
    wait_until(
        || runtime.core().workspace.sync_status().is_some(),
        "temporary token failure must not retire the registry supervisor",
    )
    .await;

    // The same engine must recover through its timers; no Retry or path event.
    edge.offline.store(false, Ordering::SeqCst);
    wait_until(
        || {
            runtime
                .core()
                .workspace
                .sync_status()
                .is_some_and(|s| s.connected)
        },
        "workspace must reconnect after the edge becomes reachable",
    )
    .await;
    assert!(auth.state().is_signed_in());
    assert!(dir.path().join("session.json").exists());
    assert_eq!(scope, WorkspaceScope::Synced);
    refresh_loop.abort();
    runtime.shutdown().await;
}
