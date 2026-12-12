//! Auth service tests: dev mode, and the WorkOS flows (headless paste-code exchange,
//! loopback callback, refresh rotation + revocation, org onboarding) against a stub
//! edge HTTP server on a plain tokio TcpListener.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use zuse_engine::{Auth, AuthConfig, AuthState};
use zuse_rpc::TokenError;

// ---------------------------------------------------------------------------
// Fake JWTs
// ---------------------------------------------------------------------------

fn base64url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[(n >> 6) as usize & 63] as char);
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[n as usize & 63] as char);
        }
    }
    out
}

/// An unsigned JWT with the claims the engine reads (`exp`/`iat` for TTL, `org_id`).
fn fake_jwt(ttl_secs: i64, org_id: Option<&str>) -> String {
    let mut claims = serde_json::json!({ "sub": "user_1", "iat": 1_000, "exp": 1_000 + ttl_secs });
    if let Some(org) = org_id {
        claims["org_id"] = serde_json::json!(org);
    }
    format!("e30.{}.sig", base64url(claims.to_string().as_bytes()))
}

// ---------------------------------------------------------------------------
// Stub edge server
// ---------------------------------------------------------------------------

#[derive(Default)]
struct StubState {
    exchanges: AtomicUsize,
    block_exchange: AtomicBool,
    exchange_started: tokio::sync::Notify,
    release_exchange: tokio::sync::Notify,
    refreshes: AtomicUsize,
    drop_refresh: AtomicBool,
    refresh_status: AtomicUsize,
    block_refresh: AtomicBool,
    refresh_started: tokio::sync::Notify,
    release_refresh: tokio::sync::Notify,
    /// Refresh tokens seen by /auth/refresh, in order.
    refresh_tokens: Mutex<Vec<String>>,
    /// TTL (seconds) for minted access tokens.
    token_ttl: AtomicUsize,
    /// org_id claim for exchange-minted tokens ("" = none).
    exchange_org: Mutex<String>,
}

struct StubEdge {
    port: u16,
    state: Arc<StubState>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for StubEdge {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl StubEdge {
    async fn start() -> StubEdge {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind stub");
        let port = listener.local_addr().expect("addr").port();
        let state = Arc::new(StubState::default());
        state.token_ttl.store(3600, Ordering::SeqCst);
        let handler_state = state.clone();
        let task = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(handle(stream, handler_state.clone()));
            }
        });
        StubEdge { port, state, task }
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

async fn read_request(stream: &mut tokio::net::TcpStream) -> Option<(String, String, String)> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = head.lines();
    let request_line = lines.next()?.to_string();
    let mut content_length = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
        {
            content_length = v.trim().parse().unwrap_or(0);
        }
    }
    let mut body = buf[header_end..].to_vec();
    while body.len() < content_length {
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();
    Some((method, target, String::from_utf8_lossy(&body).into_owned()))
}

async fn respond(stream: &mut tokio::net::TcpStream, status: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}

async fn handle(mut stream: tokio::net::TcpStream, state: Arc<StubState>) {
    let Some((method, target, body)) = read_request(&mut stream).await else {
        return;
    };
    let path = target.split('?').next().unwrap_or("");
    let ttl = state.token_ttl.load(Ordering::SeqCst) as i64;
    match (method.as_str(), path) {
        ("GET", "/health") => {
            respond(&mut stream, "200 OK", r#"{"ok":true,"auth":"workos"}"#).await;
        }
        ("POST", "/auth/exchange") => {
            let parsed: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
            if parsed.get("code").and_then(|v| v.as_str()).is_none() {
                respond(
                    &mut stream,
                    "400 Bad Request",
                    r#"{"error":"missing code"}"#,
                )
                .await;
                return;
            }
            let n = state.exchanges.fetch_add(1, Ordering::SeqCst) + 1;
            if state.block_exchange.load(Ordering::SeqCst) {
                state.exchange_started.notify_one();
                state.release_exchange.notified().await;
            }
            let org = state.exchange_org.lock().expect("lock").clone();
            let token = fake_jwt(ttl, (!org.is_empty()).then_some(org.as_str()));
            let response = serde_json::json!({
                "user": { "id": "user_1", "email": "w@example.com",
                          "firstName": "Wing", "lastName": "Test" },
                "accessToken": token,
                "refreshToken": format!("refresh-{n}"),
            });
            respond(&mut stream, "200 OK", &response.to_string()).await;
        }
        ("POST", "/auth/refresh") => {
            let parsed: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
            let refresh_token = parsed
                .get("refreshToken")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            state
                .refresh_tokens
                .lock()
                .expect("lock")
                .push(refresh_token.to_string());
            if state.block_refresh.load(Ordering::SeqCst) {
                state.refresh_started.notify_one();
                state.release_refresh.notified().await;
            }
            if state.drop_refresh.load(Ordering::SeqCst) {
                state.refreshes.fetch_add(1, Ordering::SeqCst);
                return;
            }
            let status = state.refresh_status.load(Ordering::SeqCst);
            if status != 0 {
                state.refreshes.fetch_add(1, Ordering::SeqCst);
                respond(&mut stream, &format!("{status} Unavailable"), "{}").await;
                return;
            }
            if refresh_token == "dead" {
                respond(&mut stream, "401 Unauthorized", r#"{"error":"revoked"}"#).await;
                return;
            }
            let n = state.refreshes.fetch_add(1, Ordering::SeqCst) + 1;
            let org = parsed
                .get("organizationId")
                .and_then(|v| v.as_str())
                .or(Some("org_1"));
            let response = serde_json::json!({
                "accessToken": fake_jwt(ttl, org),
                "refreshToken": format!("rotated-{n}"),
            });
            respond(&mut stream, "200 OK", &response.to_string()).await;
        }
        ("GET", "/auth/orgs") => {
            respond(
                &mut stream,
                "200 OK",
                r#"{"orgs":[{"id":"om_1","organizationId":"org_1","name":"Acme"}]}"#,
            )
            .await;
        }
        ("POST", "/auth/orgs") => {
            respond(&mut stream, "200 OK", r#"{"organizationId":"org_new"}"#).await;
        }
        _ => respond(&mut stream, "404 Not Found", r#"{"error":"not_found"}"#).await,
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn workos_config(edge_url: &str, data_dir: &std::path::Path) -> AuthConfig {
    let mut config = AuthConfig::new(edge_url, data_dir);
    config.workos_client_id = Some("client_test".into());
    config.workos_api_base = "https://authkit.example".into();
    config
}

fn query_param(url: &str, key: &str) -> Option<String> {
    url.split_once('?')?
        .1
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v.to_string())
}

async fn wait_for<T>(rx: &mut tokio::sync::watch::Receiver<T>, check: impl Fn(&T) -> bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if check(&rx.borrow()) {
                return;
            }
            rx.changed().await.expect("state channel open");
        }
    })
    .await
    .expect("state reached in time");
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[tokio::test]
async fn revoked_refresh_token_signs_out() {
    let edge = StubEdge::start().await;
    let dir = tempfile::tempdir().expect("tempdir");
    // A persisted session whose refresh token the edge rejects with a definitive 4xx.
    std::fs::write(
        dir.path().join("session.json"),
        r#"{"refreshToken":"dead","user":{"id":"user_1","email":"w@example.com"},"orgId":"org_1"}"#,
    )
    .expect("seed session");
    let auth = Auth::new(workos_config(&edge.url(), dir.path()));
    assert!(
        auth.state().is_signed_in(),
        "boots from the persisted session"
    );
    assert!(auth.loaded_workos_session());

    // The refresh is doomed → the session degrades to SignedOut and the file is gone.
    assert_eq!(auth.access_token().await, Err(TokenError::SignedOut));
    assert_eq!(auth.state(), AuthState::SignedOut);
    assert!(
        auth.loaded_workos_session(),
        "revocation must not rewrite the captured startup fact"
    );
    assert!(!dir.path().join("session.json").exists());
}

fn persisted_auth(edge: &StubEdge, dir: &std::path::Path) -> Auth {
    std::fs::write(
        dir.join("session.json"),
        r#"{"refreshToken":"offline","user":{"id":"user_1","email":"w@example.com"},"orgId":"org_1"}"#,
    ).expect("seed session");
    Auth::new(workos_config(&edge.url(), dir))
}

#[tokio::test]
async fn transient_http_statuses_do_not_revoke_the_session() {
    for status in [408, 429, 503] {
        let edge = StubEdge::start().await;
        edge.state.refresh_status.store(status, Ordering::SeqCst);
        let dir = tempfile::tempdir().unwrap();
        let auth = persisted_auth(&edge, dir.path());
        assert!(
            matches!(
                auth.access_token().await,
                Err(TokenError::TemporarilyUnavailable(_))
            ),
            "HTTP {status} must remain retryable"
        );
        assert!(auth.state().is_signed_in());
        assert!(dir.path().join("session.json").exists());
    }
}

#[tokio::test]
async fn sign_out_during_shared_refresh_does_not_restore_credentials() {
    let edge = StubEdge::start().await;
    edge.state.block_refresh.store(true, Ordering::SeqCst);
    let dir = tempfile::tempdir().unwrap();
    let auth = persisted_auth(&edge, dir.path());
    let pending = tokio::spawn({
        let auth = auth.clone();
        async move { auth.access_token().await }
    });
    tokio::time::timeout(
        Duration::from_secs(3),
        edge.state.refresh_started.notified(),
    )
    .await
    .unwrap();
    auth.sign_out();
    edge.state.release_refresh.notify_one();

    assert!(pending.await.unwrap() == Err(TokenError::SignedOut));
    assert!(auth.access_token().await.is_err());
    assert_eq!(auth.state(), AuthState::SignedOut);
    assert!(!dir.path().join("session.json").exists());
}

#[tokio::test]
async fn an_old_refresh_cannot_report_signed_out_after_a_new_sign_in() {
    for status in [200, 401, 503] {
        let edge = StubEdge::start().await;
        edge.state.block_refresh.store(true, Ordering::SeqCst);
        if status != 200 {
            edge.state.refresh_status.store(status, Ordering::SeqCst);
        }
        *edge.state.exchange_org.lock().unwrap() = "org_new".into();
        let dir = tempfile::tempdir().unwrap();
        let auth = persisted_auth(&edge, dir.path());
        let pending = tokio::spawn({
            let auth = auth.clone();
            async move { auth.access_token().await }
        });
        tokio::time::timeout(
            Duration::from_secs(3),
            edge.state.refresh_started.notified(),
        )
        .await
        .unwrap();

        auth.sign_out();
        let url = auth.start_headless_sign_in();
        let state = query_param(&url, "state").unwrap();
        auth.complete_sign_in(&format!("{state}.new-code"))
            .await
            .unwrap();
        let fresh = auth.access_token().await.unwrap();
        edge.state.release_refresh.notify_one();

        assert_eq!(
            pending.await.unwrap(),
            Ok(fresh),
            "old HTTP {status} response must not hide the new session"
        );
        assert!(
            matches!(auth.state(), AuthState::SignedIn { org_id: Some(org), .. } if org == "org_new")
        );
        let stored: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.path().join("session.json")).unwrap())
                .unwrap();
        assert_eq!(stored["refreshToken"], "refresh-1");
    }
}

#[tokio::test]
async fn loopback_callback_completes_headed_sign_in() {
    let edge = StubEdge::start().await;
    *edge.state.exchange_org.lock().expect("lock") = "org_1".into();
    let dir = tempfile::tempdir().expect("tempdir");
    let auth = Auth::new(workos_config(&edge.url(), dir.path()));

    let url = auth.start_sign_in().await.expect("authorize url");
    let redirect = query_param(&url, "redirect_uri").expect("redirect");
    assert!(
        redirect.starts_with("http%3A%2F%2F127.0.0.1%3A"),
        "loopback redirect: {redirect}"
    );
    let state = query_param(&url, "state").expect("state");
    let callback: String = redirect.replace("%3A", ":").replace("%2F", "/");

    // A wrong/expired state is rejected without touching the exchange endpoint.
    let bad = reqwest::get(format!("{callback}?code=abc&state=wrong"))
        .await
        .expect("bad cb");
    assert_eq!(bad.status().as_u16(), 400);
    assert_eq!(edge.state.exchanges.load(Ordering::SeqCst), 0);

    // The browser hits the loopback callback → the engine exchanges the code with the
    // edge and the session lands org-scoped.
    let ok = reqwest::get(format!("{callback}?code=abc&state={state}"))
        .await
        .expect("cb");
    assert_eq!(ok.status().as_u16(), 200);
    let mut state_rx = auth.watch_state();
    wait_for(&mut state_rx, |s| s.is_signed_in()).await;
    assert_eq!(edge.state.exchanges.load(Ordering::SeqCst), 1);
    assert!(
        matches!(auth.state(), AuthState::SignedIn { org_id: Some(org), user } if org == "org_1" && user.name.as_deref() == Some("Wing Test"))
    );
}

#[tokio::test]
async fn sign_out_invalidates_pending_and_in_flight_oauth_callbacks() {
    let edge = StubEdge::start().await;
    *edge.state.exchange_org.lock().expect("lock") = "org_1".into();
    let dir = tempfile::tempdir().expect("tempdir");
    let auth = Auth::new(workos_config(&edge.url(), dir.path()));

    let first_url = auth.start_sign_in().await.expect("authorize url");
    let callback = query_param(&first_url, "redirect_uri")
        .expect("redirect")
        .replace("%3A", ":")
        .replace("%2F", "/");
    let first_state = query_param(&first_url, "state").expect("state");
    auth.sign_out();
    let canceled_pending = reqwest::get(format!("{callback}?code=old&state={first_state}"))
        .await
        .expect("pending callback response");
    assert_eq!(canceled_pending.status().as_u16(), 400);
    assert_eq!(edge.state.exchanges.load(Ordering::SeqCst), 0);

    edge.state.block_exchange.store(true, Ordering::SeqCst);
    let second_url = auth.start_sign_in().await.expect("second authorize url");
    let second_state = query_param(&second_url, "state").expect("second state");
    let callback_request = tokio::spawn(reqwest::get(format!(
        "{callback}?code=in-flight&state={second_state}"
    )));
    tokio::time::timeout(
        Duration::from_secs(5),
        edge.state.exchange_started.notified(),
    )
    .await
    .expect("exchange did not start");

    auth.sign_out();
    edge.state.release_exchange.notify_one();
    let canceled_exchange = callback_request
        .await
        .expect("callback task")
        .expect("in-flight callback response");

    assert_eq!(canceled_exchange.status().as_u16(), 409);
    assert_eq!(auth.state(), AuthState::SignedOut);
    assert!(!dir.path().join("session.json").exists());
    assert_eq!(edge.state.exchanges.load(Ordering::SeqCst), 1);
}

// ---------------------------------------------------------------------------
// Browser sign-in routing
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Account browser sign-in (authorization code + PKCE over a loopback redirect)
// ---------------------------------------------------------------------------
