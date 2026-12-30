use super::*;
// Appended inside the exact source-bound hosted module by the private test harness.
#[cfg(test)]
mod hosted_session_tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use std::sync::atomic::AtomicUsize;
    use tower::ServiceExt;

    struct Service;
    #[async_trait::async_trait]
    impl RpcService for Service {
        async fn handle(
            &self,
            _: &str,
            _: serde_json::Value,
        ) -> Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
            Ok(zuse_rpc::RpcReply::Value(serde_json::Value::Null))
        }
    }
    struct Sessions(Arc<AtomicUsize>);
    impl Factory for Sessions {
        fn create(&self, public_controller_id: &str) -> anyhow::Result<SessionService> {
            // The actual browser draft bridge uses UUID::parse_str(device).
            anyhow::ensure!(
                uuid::Uuid::parse_str(public_controller_id).is_ok(),
                "browser draft storage requires a UUID controller identity"
            );
            let retired = self.0.clone();
            Ok(SessionService {
                rpc: Arc::new(Service),
                retire: Arc::new(move || {
                    retired.fetch_add(1, Ordering::SeqCst);
                }),
                account: Arc::new(|| None),
                closed: CancellationToken::new(),
            })
        }
    }
    fn server(count: Arc<AtomicUsize>, max: usize) -> HostedBrowser {
        HostedBrowser::new(
            "https://cloud.example",
            Arc::new(Sessions(count)),
            max,
            Duration::from_secs(60),
        )
        .unwrap()
    }
    fn headers(cookie: Option<&str>) -> HeaderMap {
        let mut result = HeaderMap::new();
        result.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://cloud.example"),
        );
        result.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
        if let Some(cookie) = cookie {
            result.insert(header::COOKIE, HeaderValue::from_str(cookie).unwrap());
        }
        result
    }
    async fn call(
        server: &HostedBrowser,
        method: &str,
        path: &str,
        headers: HeaderMap,
    ) -> Response {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .body(Body::empty())
            .unwrap();
        *request.headers_mut() = headers;
        server.clone().router().oneshot(request).await.unwrap()
    }
    fn cookie(response: &Response) -> String {
        response.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned()
    }
    #[tokio::test]
    async fn anonymous_bootstrap_is_scoped_and_csrf_fails_before_creation() {
        let count = Arc::new(AtomicUsize::new(0));
        let server = server(count.clone(), 2);
        assert_eq!(
            call(&server, "POST", "/api/session/check", HeaderMap::new())
                .await
                .status(),
            StatusCode::FORBIDDEN
        );
        let mut foreign = headers(None);
        foreign.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://foreign.example"),
        );
        assert_eq!(
            call(&server, "POST", "/api/session/check", foreign)
                .await
                .status(),
            StatusCode::FORBIDDEN
        );
        let mut cross_site = headers(None);
        cross_site.insert("sec-fetch-site", HeaderValue::from_static("cross-site"));
        assert_eq!(
            call(&server, "POST", "/api/session/check", cross_site)
                .await
                .status(),
            StatusCode::FORBIDDEN
        );
        assert!(server.sessions.lock().unwrap().is_empty());
        let a = call(&server, "POST", "/api/session/check", headers(None)).await;
        assert_eq!(a.status(), StatusCode::OK);
        let ca = cookie(&a);
        let b = call(&server, "POST", "/api/session/check", headers(None)).await;
        let cb = cookie(&b);
        assert_ne!(ca, cb);
        assert_eq!(server.sessions.lock().unwrap().len(), 2);
        let ea = server.lookup(&headers(Some(&ca))).unwrap();
        let eb = server.lookup(&headers(Some(&cb))).unwrap();
        assert!(!Arc::ptr_eq(&ea, &eb));
        assert!(!Arc::ptr_eq(&ea.service.rpc, &eb.service.rpc));
        assert_eq!(
            call(&server, "POST", "/api/session/check", headers(Some(&ca)))
                .await
                .status(),
            StatusCode::OK
        );
        assert_eq!(
            call(&server, "POST", "/api/session/check", headers(None))
                .await
                .status(),
            StatusCode::TOO_MANY_REQUESTS
        );
        assert!(
            a.headers()[header::SET_COOKIE]
                .to_str()
                .unwrap()
                .contains("HttpOnly; Secure; SameSite=Strict")
        );
        assert_eq!(a.headers()[header::CACHE_CONTROL], "no-store");
        assert_eq!(count.load(Ordering::SeqCst), 0);
    }
    #[tokio::test(start_paused = true)]
    async fn logout_and_expiry_retire_exactly_once_without_retiring_peer() {
        let count = Arc::new(AtomicUsize::new(0));
        let server = server(count.clone(), 2);
        let ca = cookie(&call(&server, "POST", "/api/session/check", headers(None)).await);
        let cb = cookie(&call(&server, "POST", "/api/session/check", headers(None)).await);
        let a = server.lookup(&headers(Some(&ca))).unwrap();
        let b = server.lookup(&headers(Some(&cb))).unwrap();
        assert_eq!(
            call(&server, "DELETE", "/api/session", headers(Some(&ca)))
                .await
                .status(),
            StatusCode::NO_CONTENT
        );
        assert!(a.closed.is_cancelled());
        assert!(!b.closed.is_cancelled());
        assert_eq!(count.load(Ordering::SeqCst), 1);
        drop(a);
        assert_eq!(count.load(Ordering::SeqCst), 1);
        tokio::time::advance(Duration::from_secs(61)).await;
        assert!(server.lookup(&headers(Some(&cb))).is_none());
        assert!(b.closed.is_cancelled());
        drop(b);
        assert_eq!(count.load(Ordering::SeqCst), 2);
        let fresh = call(&server, "POST", "/api/session/check", headers(Some(&cb))).await;
        assert_eq!(fresh.status(), StatusCode::OK);
        assert_eq!(fresh.headers()[CHANGED], "1");
        assert_ne!(cookie(&fresh), cb);
    }
    #[tokio::test]
    async fn duplicate_cookie_cannot_select_an_actor_and_socket_slots_are_nonwaiting() {
        let server = server(Arc::new(AtomicUsize::new(0)), 2);
        let ca = cookie(&call(&server, "POST", "/api/session/check", headers(None)).await);
        assert!(
            server
                .lookup(&headers(Some(&format!("{ca}; {ca}"))))
                .is_none()
        );
        let entry = server.lookup(&headers(Some(&ca))).unwrap();
        let mut session_sockets = Vec::new();
        for _ in 0..DEFAULT_SESSION_SOCKETS {
            session_sockets.push(entry.sockets.clone().try_acquire_owned().unwrap());
        }
        assert!(entry.sockets.clone().try_acquire_owned().is_err());
        drop(session_sockets.pop());
        assert!(entry.sockets.clone().try_acquire_owned().is_ok());
        drop(session_sockets);
        let mut global = Vec::new();
        for _ in 0..DEFAULT_GLOBAL_SOCKETS {
            global.push(server.slots.clone().try_acquire_owned().unwrap());
        }
        assert!(server.slots.clone().try_acquire_owned().is_err());
        drop(global);
        assert!(server.slots.clone().try_acquire_owned().is_ok());
    }

    #[tokio::test]
    async fn hosted_assets_serve_precompressed_sidecars_gzip_and_immutable_cache_headers() {
        use flate2::read::GzDecoder;
        use std::io::Read;

        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("index.html"),
            r#"<!doctype html><script type="module" src="/app/zuse-web-01234567.js"></script>"#,
        )
        .unwrap();
        let raw_wasm = vec![b'W'; 8192];
        let br_wasm = b"precompressed-br-payload";
        std::fs::write(dir.path().join("zuse-web-01234567_bg.wasm"), &raw_wasm).unwrap();
        std::fs::write(dir.path().join("zuse-web-01234567_bg.wasm.br"), br_wasm).unwrap();

        let raw_js =
            "export const chatChunk = \"assistant streaming response payload\";\n".repeat(64);
        std::fs::write(dir.path().join("zuse-web-01234567.js"), &raw_js).unwrap();

        let router = server(Arc::new(AtomicUsize::new(0)), 2)
            .router_with_assets(dir.path().to_path_buf())
            .unwrap();

        // 1. Precompressed .br sidecar + immutable cache policy on fingerprinted wasm
        let br_req = Request::builder()
            .method("GET")
            .uri("/app/zuse-web-01234567_bg.wasm")
            .header(header::ACCEPT_ENCODING, "br, gzip")
            .body(Body::empty())
            .unwrap();
        let br_res = router.clone().oneshot(br_req).await.unwrap();
        assert_eq!(br_res.status(), StatusCode::OK);
        assert_eq!(br_res.headers()[header::CONTENT_ENCODING], "br");
        assert_eq!(
            br_res.headers()[header::CACHE_CONTROL],
            "public, max-age=31536000, immutable"
        );
        let vary = br_res
            .headers()
            .get_all(header::VARY)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .collect::<Vec<_>>()
            .join(",")
            .to_ascii_lowercase();
        assert!(vary.contains("accept-encoding"));
        assert_eq!(
            br_res.headers()["cross-origin-opener-policy"],
            "same-origin"
        );
        assert_eq!(
            br_res.headers()["cross-origin-embedder-policy"],
            "require-corp"
        );
        let br_body = axum::body::to_bytes(br_res.into_body(), 1024 * 1024)
            .await
            .unwrap();
        assert_eq!(br_body.as_ref(), br_wasm);

        // 2. Dynamic gzip fallback on fingerprinted JS without a sidecar
        let gz_req = Request::builder()
            .method("GET")
            .uri("/app/zuse-web-01234567.js")
            .header(header::ACCEPT_ENCODING, "gzip")
            .body(Body::empty())
            .unwrap();
        let gz_res = router.clone().oneshot(gz_req).await.unwrap();
        assert_eq!(gz_res.status(), StatusCode::OK);
        assert_eq!(gz_res.headers()[header::CONTENT_ENCODING], "gzip");
        assert_eq!(
            gz_res.headers()[header::CACHE_CONTROL],
            "public, max-age=31536000, immutable"
        );
        let gz_body = axum::body::to_bytes(gz_res.into_body(), 1024 * 1024)
            .await
            .unwrap();
        assert!(gz_body.len() < raw_js.len() / 5);
        eprintln!(
            "NBR PR1 measurement: hosted /app/ JS asset raw={} B -> gzip={} B ({:.1}% reduction), .br sidecar={} B -> {} B",
            raw_js.len(),
            gz_body.len(),
            (1.0 - gz_body.len() as f64 / raw_js.len() as f64) * 100.0,
            raw_wasm.len(),
            br_body.len(),
        );
        let mut decoded = String::new();
        GzDecoder::new(gz_body.as_ref())
            .read_to_string(&mut decoded)
            .unwrap();
        assert_eq!(decoded, raw_js);

        // 3. HTML entry and SPA fallback remain no-cache
        let html_res = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/app/index.html")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(html_res.status(), StatusCode::OK);
        assert_eq!(html_res.headers()[header::CACHE_CONTROL], "no-cache");

        // 4. The root leads to the browser's own origin and keeps its query
        for (uri, location) in [
            ("/", "https://cloud.example/app/"),
            (
                "/?plugin_ticket=ticket&plugin_tenant=personal%3Aa",
                "https://cloud.example/app/?plugin_ticket=ticket&plugin_tenant=personal%3Aa",
            ),
            ("//foreign.example/", ""),
        ] {
            let response = router
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(uri)
                        .header(header::HOST, "api.example")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let found = response
                .headers()
                .get(header::LOCATION)
                .map_or("", |value| value.to_str().unwrap());
            assert_eq!(found, location, "{uri}");
        }

        // 5. Session check remains uncached
        let session_res = call(
            &server(Arc::new(AtomicUsize::new(0)), 2),
            "POST",
            "/api/session/check",
            headers(None),
        )
        .await;
        assert_eq!(session_res.headers()[header::CACHE_CONTROL], "no-store");
    }

    struct StreamService;
    #[async_trait::async_trait]
    impl RpcService for StreamService {
        async fn handle(
            &self,
            method: &str,
            _params: serde_json::Value,
        ) -> Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
            use futures::stream;
            match method {
                "StreamChat" => {
                    let items = (0..24).map(|i| {
                        serde_json::json!({
                            "type": "transcriptDelta",
                            "workspaceId": "ws-hosted-01",
                            "sessionId": "sess-01",
                            "seq": i,
                            "delta": {
                                "role": "assistant",
                                "partType": "text",
                                "text": format!("Streaming chunk {i}: repetitive cloud chat response segment over hosted browser socket. ")
                            }
                        })
                    });
                    Ok(zuse_rpc::RpcReply::Stream(Box::pin(stream::iter(items))))
                }
                _ => Ok(zuse_rpc::RpcReply::Value(serde_json::Value::Null)),
            }
        }
    }

    struct StreamSessions;
    impl Factory for StreamSessions {
        fn create(&self, _public_controller_id: &str) -> anyhow::Result<SessionService> {
            Ok(SessionService {
                rpc: Arc::new(StreamService),
                retire: Arc::new(|| {}),
                account: Arc::new(|| Some("ada".into())),
                closed: CancellationToken::new(),
            })
        }
    }

    #[tokio::test]
    async fn only_the_web_apps_own_requests_say_who_is_signed_in() {
        let server = HostedBrowser::new(
            "https://cloud.example",
            Arc::new(StreamSessions),
            4,
            Duration::from_secs(60),
        )
        .unwrap();
        let checked = call(&server, "POST", "/api/session/check", headers(None)).await;
        let mut request = headers(Some(&cookie(&checked)));
        assert_eq!(server.account(&request).as_deref(), Some("ada"));
        assert_eq!(server.account(&headers(None)), None);
        let elsewhere = HeaderValue::from_static("https://evil.example");
        request.insert(header::ORIGIN, elsewhere);
        assert_eq!(server.account(&request), None);
    }

    #[tokio::test]
    async fn hosted_websocket_negotiates_deflate_stream_and_preserves_uncompressed_fallback() {
        use futures::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::{Message as WsMessage, client::IntoClientRequest};

        let hosted = HostedBrowser::new(
            "https://cloud.example",
            Arc::new(StreamSessions),
            4,
            Duration::from_secs(60),
        )
        .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = hosted.clone().router();
        let server_task = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });

        let base_http = format!("http://{addr}");
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let session_res = client
            .post(format!("{base_http}/api/session/check"))
            .header("Origin", "https://cloud.example")
            .header("Sec-Fetch-Site", "same-origin")
            .send()
            .await
            .unwrap();
        assert_eq!(session_res.status(), reqwest::StatusCode::OK);
        let session_cookie = session_res.headers()[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();

        let connect_and_measure = |query: &str| {
            let query = query.to_owned();
            let session_cookie = session_cookie.clone();
            async move {
                let mut req = format!("ws://{addr}/api/rpc{query}")
                    .into_client_request()
                    .unwrap();
                req.headers_mut()
                    .insert("Origin", "https://cloud.example".parse().unwrap());
                req.headers_mut()
                    .insert("Sec-Fetch-Site", "same-origin".parse().unwrap());
                req.headers_mut()
                    .insert("Cookie", session_cookie.parse().unwrap());
                let (mut ws, _) = tokio_tungstenite::connect_async(req).await.unwrap();
                ws.send(WsMessage::Text(
                    r#"{"id":1,"method":"StreamChat","params":{}}"#.into(),
                ))
                .await
                .unwrap();

                let mut wire_bytes = 0usize;
                let mut frames = Vec::new();
                let mut inflight = flate2::Decompress::new(true);
                loop {
                    let msg = ws.next().await.unwrap().unwrap();
                    match msg {
                        WsMessage::Text(text) => {
                            wire_bytes += text.len();
                            for line in text.lines() {
                                let v: serde_json::Value = serde_json::from_str(line).unwrap();
                                let done = v["done"] == true;
                                frames.push(v);
                                if done {
                                    return (wire_bytes, frames);
                                }
                            }
                        }
                        WsMessage::Binary(bytes) => {
                            wire_bytes += bytes.len();
                            assert!(bytes.len() > 6 && &bytes[..2] == b"ZD");
                            let expected =
                                u32::from_le_bytes(bytes[2..6].try_into().unwrap()) as usize;
                            let mut out = vec![0u8; expected];
                            let before_out = inflight.total_out();
                            let before_in = inflight.total_in();
                            let mut in_pos = 6usize;
                            let mut out_pos = 0usize;
                            while out_pos < expected {
                                let status = inflight
                                    .decompress(
                                        &bytes[in_pos..],
                                        &mut out[out_pos..],
                                        flate2::FlushDecompress::Sync,
                                    )
                                    .unwrap();
                                in_pos = 6 + (inflight.total_in() - before_in) as usize;
                                out_pos = (inflight.total_out() - before_out) as usize;
                                if matches!(
                                    status,
                                    flate2::Status::StreamEnd | flate2::Status::BufError
                                ) && out_pos == expected
                                {
                                    break;
                                }
                            }
                            assert_eq!(out_pos, expected);
                            let text = String::from_utf8(out).unwrap();
                            let mut done = false;
                            for line in text.lines() {
                                let v: serde_json::Value = serde_json::from_str(line).unwrap();
                                done |= v["done"] == true;
                                frames.push(v);
                            }
                            if done {
                                return (wire_bytes, frames);
                            }
                        }
                        WsMessage::Ping(p) => {
                            ws.send(WsMessage::Pong(p)).await.unwrap();
                        }
                        WsMessage::Close(_) => panic!("unexpected close"),
                        _ => {}
                    }
                }
            }
        };

        let (plain_bytes, plain_frames) = connect_and_measure("").await;
        let (compressed_bytes, compressed_frames) =
            connect_and_measure("?rpcCompression=deflate-stream-v1").await;
        assert_eq!(plain_frames, compressed_frames);
        assert_eq!(compressed_frames.len(), 25); // 24 items + done
        assert!(
            compressed_bytes * 100 <= plain_bytes * 40,
            "expected >60% reduction: plain={plain_bytes}, compressed={compressed_bytes}"
        );
        eprintln!(
            "NBR PR1 measurement: hosted /api/rpc StreamChat plain={plain_bytes} B -> deflate-stream-v1={compressed_bytes} B ({:.1}% reduction)",
            (1.0 - compressed_bytes as f64 / plain_bytes as f64) * 100.0
        );

        server_task.abort();
    }
}
