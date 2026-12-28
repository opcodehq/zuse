use super::*;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

#[test]
fn payload_boundary_rejects_content_and_unknown_events() {
    assert!(sanitize("untrusted title", json!({})).is_none());
    assert_eq!(
        sanitize(
            "turn completed",
            json!({
                "provider": "my private integration", "tool_count": 4,
                "tool_failure_count": -1, "duration_ms": 12,
                "prompt": "private", "path": "/home/private", "error": "secret",
                "input_tokens": "credential", "model": "private-model"
            })
        ),
        Some(json!({"tool_count": 4, "duration_ms": 12, "model": "custom"}))
    );
    assert!(feature("ReadWorkspaceFile", &json!({})).is_none());
    assert_eq!(
        feature("Mutate", &json!({"op": "createChat", "title": "secret"})),
        Some("chat created")
    );
    assert!(feature("Mutate", &json!({"op": "private"})).is_none());
}

#[test]
fn vendor_models_are_scoped_and_custom_identifiers_are_redacted() {
    let models = HashMap::from([("codex".into(), HashSet::from(["gpt-6-astra".into()]))]);
    let valid = sanitize_with_models(
        "message submitted",
        json!({"provider": "codex", "model": "gpt-6-astra",
        "reasoning_effort": "high", "permission_mode": "workspace-write", "plan_mode": true}),
        &models,
    )
    .unwrap();
    assert_eq!(valid["model"], "gpt-6-astra");
    assert_eq!(valid["reasoning_effort"], "high");
    assert_eq!(valid["plan_mode"], true);
    for provider in ["acp", "opencode", "claude"] {
        let redacted = sanitize_with_models(
            "turn started",
            json!({"provider": provider, "model": "gpt-6-astra"}),
            &models,
        )
        .unwrap();
        assert_eq!(redacted["model"], "custom");
    }
    let omp = sanitize_with_models(
        "turn started",
        json!({"provider": "omp", "model": "default"}),
        &models,
    )
    .unwrap();
    assert_eq!(omp["provider"], "omp");
    let invalid = sanitize_with_models("turn completed", json!({"provider": "codex", "model": "company-private-model",
        "actual_model": "https://private/model", "reasoning_effort": "secret setting", "prompt": "private prompt"}), &models).unwrap();
    assert_eq!(invalid["model"], "custom");
    assert_eq!(invalid["actual_model"], "custom");
    assert!(!invalid.to_string().contains("private"));
}

#[tokio::test]
async fn persisted_opt_out_and_account_rotation() {
    let dir = tempfile::tempdir().unwrap();
    let analytics = Analytics::start(dir.path(), "test".into(), "http://127.0.0.1:1".into(), true);
    let original = analytics
        .0
        .state
        .lock()
        .unwrap()
        .preference
        .anonymous_id
        .clone();
    let install = analytics
        .0
        .state
        .lock()
        .unwrap()
        .preference
        .install_id
        .clone();
    analytics.set_account(Some("private-account"));
    let id = analytics.0.state.lock().unwrap().account.clone().unwrap();
    assert_eq!(id, account_id("private-account"));
    assert!(!id.contains("private-account"));
    analytics.set_account(None);
    assert_eq!(
        analytics.0.state.lock().unwrap().preference.install_id,
        install
    );
    assert_ne!(
        original,
        analytics.0.state.lock().unwrap().preference.anonymous_id
    );
    analytics.set_enabled(false).unwrap();
    analytics.shutdown().await;
    let reopened = Analytics::start(dir.path(), "test".into(), "http://127.0.0.1:1".into(), true);
    assert!(!reopened.status().enabled);
    reopened.shutdown().await;
}

#[tokio::test]
async fn an_administrators_no_sends_nothing_and_keeps_the_preference() {
    let (url, request) = server("200 OK").await;
    let dir = tempfile::tempdir().unwrap();
    let analytics = Analytics::start(dir.path(), "test".into(), url, true);
    analytics.capture("app opened", json!({}));
    analytics.set_blocked(Some("Managed".into()));
    analytics.capture("app opened", json!({}));
    assert!(!analytics.status().enabled);
    assert_eq!(
        analytics.set_enabled(true).err().unwrap().to_string(),
        "Managed"
    );
    analytics.set_blocked(None);
    assert!(analytics.status().enabled);
    analytics.set_blocked(Some("Managed".into()));
    analytics.shutdown().await;
    assert!(!request.is_finished());
    request.abort();
}

#[tokio::test]
async fn malformed_consent_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("analytics.json"), b"broken").unwrap();
    let analytics = Analytics::start(dir.path(), "test".into(), "http://127.0.0.1:1".into(), true);
    assert!(!analytics.status().enabled);
    analytics.shutdown().await;
}

async fn server(status: &'static str) -> (String, tokio::task::JoinHandle<Value>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let handle = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut bytes = Vec::new();
        let body = loop {
            let mut buffer = [0; 8192];
            let count = stream.read(&mut buffer).await.unwrap();
            assert_ne!(count, 0);
            bytes.extend_from_slice(&buffer[..count]);
            if let Some(end) = bytes.windows(4).position(|v| v == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&bytes[..end]);
                let length: usize = headers
                    .lines()
                    .find_map(|line| {
                        line.to_lowercase()
                            .strip_prefix("content-length: ")
                            .map(str::to_owned)
                    })
                    .unwrap()
                    .parse()
                    .unwrap();
                if bytes.len() >= end + 4 + length {
                    break serde_json::from_slice(&bytes[end + 4..end + 4 + length]).unwrap();
                }
            }
        };
        stream
            .write_all(
                format!("HTTP/1.1 {status}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}")
                    .as_bytes(),
            )
            .await
            .unwrap();
        body
    });
    (url, handle)
}

#[tokio::test]
async fn revocation_discards_queued_events_before_delivery() {
    let (url, request) = server("200 OK").await;
    let dir = tempfile::tempdir().unwrap();
    let analytics = Analytics::start(dir.path(), "test".into(), url, true);
    analytics.capture("app opened", json!({}));
    analytics.capture_from("desktop", "palette opened", json!({}));
    analytics.set_enabled(false).unwrap();
    analytics.capture("app opened", json!({}));
    analytics.shutdown().await;
    assert!(!request.is_finished());
    request.abort();
}
