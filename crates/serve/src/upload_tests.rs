use super::*;
use async_trait::async_trait;
use axum::http::Request;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tower::ServiceExt;
use zuse_rpc::{RpcError, RpcReply};

#[derive(Default)]
struct UploadLedger {
    chunks: Mutex<Vec<(u64, String)>>,
    committed: Mutex<Option<Vec<u8>>>,
    wrote_chunk: tokio::sync::Notify,
}
#[async_trait]
impl RpcService for UploadLedger {
    async fn handle(&self, method: &str, params: serde_json::Value) -> Result<RpcReply, RpcError> {
        match method {
            zuse_protocol::methods::UPLOAD_CHUNK => {
                self.chunks.lock().unwrap().push((
                    params["seq"].as_u64().unwrap(),
                    params["data"].as_str().unwrap().into(),
                ));
                self.wrote_chunk.notify_one();
                RpcReply::value(&serde_json::json!({"ok":true}))
            }
            zuse_protocol::methods::UPLOAD_COMMIT => {
                let mut chunks = self.chunks.lock().unwrap().clone();
                chunks.sort_by_key(|(seq, _)| *seq);
                let encoded = chunks.into_iter().map(|(_, data)| data).collect::<String>();
                *self.committed.lock().unwrap() = Some(STANDARD.decode(encoded).unwrap());
                RpcReply::value(&serde_json::json!({"path":"uploads/fixture/image.png"}))
            }
            _ => unreachable!(),
        }
    }
}

struct SwitchableUploadHost {
    a: Arc<UploadLedger>,
    b: Arc<UploadLedger>,
    current_a: AtomicBool,
    captures: AtomicUsize,
    uncaptured_writes: AtomicUsize,
    captured: tokio::sync::Notify,
}
#[async_trait]
impl RpcService for SwitchableUploadHost {
    async fn handle(&self, method: &str, params: serde_json::Value) -> Result<RpcReply, RpcError> {
        self.uncaptured_writes.fetch_add(1, Ordering::SeqCst);
        let current = if self.current_a.load(Ordering::SeqCst) {
            &self.a
        } else {
            &self.b
        };
        current.handle(method, params).await
    }
    async fn capture_operation(
        &self,
        binding: Option<String>,
    ) -> Result<Option<Arc<dyn RpcService>>, RpcError> {
        self.captures.fetch_add(1, Ordering::SeqCst);
        // Explicit captured operations may use a known historical same-actor
        // binding (e.g. a file picker opened before foreground selection).
        // Ordinary stale private RPC admission is tested by NativeRuntimeHost.
        let captured: Arc<dyn RpcService> = match binding.as_deref() {
            Some("binding-a") => self.a.clone(),
            Some("binding-b") => self.b.clone(),
            _ => {
                return Err(RpcError::Failed(
                    "Unknown or expired workspace binding".into(),
                ));
            }
        };
        self.captured.notify_one();
        Ok(Some(captured))
    }
}

#[tokio::test]
async fn actual_http_upload_captures_one_profile_before_streaming_and_rejects_unknown_scope() {
    let a = Arc::new(UploadLedger::default());
    let b = Arc::new(UploadLedger::default());
    let host = Arc::new(SwitchableUploadHost {
        a: a.clone(),
        b: b.clone(),
        current_a: AtomicBool::new(true),
        captures: AtomicUsize::new(0),
        uncaptured_writes: AtomicUsize::new(0),
        captured: tokio::sync::Notify::new(),
    });
    let browser = BrowserServer::new(host.clone(), "a".repeat(64), None).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(listener, browser.router(PathBuf::new()))
            .await
            .unwrap()
    });
    let bytes = (0..500_003).map(|i| (i % 251) as u8).collect::<Vec<_>>();
    let (tx, rx) = tokio::sync::mpsc::channel::<Vec<u8>>(2);
    tx.send(bytes[..196608].to_vec()).await.unwrap();
    let stream = futures::stream::unfold(rx, |mut rx| async move {
        rx.recv()
            .await
            .map(|bytes| (Ok::<_, std::io::Error>(bytes), rx))
    });
    let client = reqwest::Client::new();
    let request = client
        .post(format!("{origin}/api/attachments?name=private.bin"))
        .header("origin", &origin)
        .header("cookie", format!("zuse_session={}", "a".repeat(64)))
        .header("x-zuse-profile", "binding-a")
        .body(reqwest::Body::wrap_stream(stream));
    let uploading = tokio::spawn(async move { request.send().await.unwrap() });
    tokio::time::timeout(std::time::Duration::from_secs(3), host.captured.notified())
        .await
        .expect("profile captured before body completes");
    tokio::time::timeout(std::time::Duration::from_secs(3), a.wrote_chunk.notified())
        .await
        .expect("first body chunk reached original profile");
    assert!(a.committed.lock().unwrap().is_none());
    host.current_a.store(false, Ordering::SeqCst);
    tx.send(bytes[196608..].to_vec()).await.unwrap();
    drop(tx);
    let response = tokio::time::timeout(std::time::Duration::from_secs(3), uploading)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        a.committed.lock().unwrap().as_deref(),
        Some(bytes.as_slice())
    );
    assert!(b.chunks.lock().unwrap().is_empty());
    assert!(b.committed.lock().unwrap().is_none());
    assert_eq!(
        host.captures.load(Ordering::SeqCst),
        1,
        "one immutable authority capture for all HTTP chunks and commit"
    );
    assert_eq!(host.uncaptured_writes.load(Ordering::SeqCst), 0);
    let a_chunks = a.chunks.lock().unwrap().len();
    assert!(
        host.capture_operation(Some("binding-a".into()))
            .await
            .unwrap()
            .is_some(),
        "a known same-actor captured scope remains valid after switching"
    );
    for binding in [None, Some("unknown-binding")] {
        let mut denied = client
            .post(format!("{origin}/api/attachments?name=unknown.bin"))
            .header("origin", &origin)
            .header("cookie", format!("zuse_session={}", "a".repeat(64)))
            .body("must not write");
        if let Some(binding) = binding {
            denied = denied.header("x-zuse-profile", binding);
        }
        assert_eq!(denied.send().await.unwrap().status(), StatusCode::CONFLICT);
    }
    assert_eq!(a.chunks.lock().unwrap().len(), a_chunks);
    assert!(b.chunks.lock().unwrap().is_empty());
    assert!(b.committed.lock().unwrap().is_none());
    assert_eq!(host.uncaptured_writes.load(Ordering::SeqCst), 0);
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn browser_upload_preserves_bytes_across_arbitrary_http_chunks() {
    let ledger = Arc::new(UploadLedger::default());
    let server = BrowserServer::new(ledger.clone(), "a".repeat(64), None).unwrap();
    let bytes = (0..500_003).map(|i| (i % 251) as u8).collect::<Vec<_>>();
    let chunks = bytes
        .chunks(100_001)
        .map(|c| Ok::<_, std::io::Error>(c.to_vec()))
        .collect::<Vec<_>>();
    let request = Request::builder()
        .method("POST")
        .uri("/api/attachments?name=image.png")
        .header("host", "127.0.0.1:27656")
        .header("origin", "http://127.0.0.1:27656")
        .header("cookie", format!("zuse_session={}", "a".repeat(64)))
        .body(Body::from_stream(futures::stream::iter(chunks)))
        .unwrap();
    let response = server
        .router(PathBuf::new())
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        ledger.committed.lock().unwrap().as_deref(),
        Some(bytes.as_slice())
    );
}

#[tokio::test]
async fn foreign_origin_upload_cannot_write_to_the_engine() {
    let ledger = Arc::new(UploadLedger::default());
    let server = BrowserServer::new(ledger.clone(), "a".repeat(64), None).unwrap();
    let request = Request::builder()
        .method("POST")
        .uri("/api/attachments?name=payload.txt")
        .header("host", "127.0.0.1:27656")
        .header("origin", "https://foreign.example")
        .header("cookie", format!("zuse_session={}", "a".repeat(64)))
        .body(Body::from("untrusted content"))
        .unwrap();
    let response = server
        .router(PathBuf::new())
        .oneshot(request)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(ledger.chunks.lock().unwrap().is_empty());
    assert!(ledger.committed.lock().unwrap().is_none());
}
