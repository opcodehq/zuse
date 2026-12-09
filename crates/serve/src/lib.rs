//! Authenticated browser transport over the engine's canonical RPC dispatch.

use axum::{
    Json, Router,
    body::Body,
    extract::{Query, State, WebSocketUpgrade},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
    serve::ListenerExt,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures::StreamExt;
use serde::Deserialize;
use std::{path::PathBuf, sync::Arc};
use subtle::ConstantTimeEq;
use tokio::{net::TcpListener, sync::mpsc};
use tower_http::set_header::SetResponseHeaderLayer;
use zuse_rpc::RpcService;
mod access_token;
mod assets;
mod browser_io;
pub mod hosted;

// Let slow receivers apply backpressure before stale transcript frames pile up.
const SOCKET_OUTPUT_CAPACITY: usize = 8;
const SOCKET_OUTPUT_BYTES: usize = 8 * 1024 * 1024;
pub mod managed;
pub mod pair_requests;
mod paired;
mod paired_session;
pub mod relay;
mod tls;
pub use paired_session::PairedSessions;
pub use tls::TlsConfig;

/// Streamed replies are many small frames; Nagle would hold each one back for
/// the previous frame's delayed ACK.
pub(crate) fn no_delay(stream: &mut tokio::net::TcpStream) {
    let _ = stream.set_nodelay(true);
}

#[derive(Clone)]
pub struct BrowserServer {
    service: Arc<dyn RpcService>,
    pairings: Option<(zuse_remote::authority::Authority, String)>,
    managed: Option<Arc<dyn managed::Authority>>,
    pair_requests: Option<Arc<dyn pair_requests::PairRequests>>,
    paired_slots: Arc<tokio::sync::Semaphore>,
    paired_sessions: Arc<PairedSessions>,
    owns_sessions: bool,
    advertised_routes: tokio::sync::watch::Receiver<Vec<zuse_remote::Route>>,
    token: Arc<str>,
    public_origin: Option<String>,
    secure_transport: bool,
    shutdown: tokio_util::sync::CancellationToken,
    connections: tokio_util::task::TaskTracker,
}

impl BrowserServer {
    pub fn new(
        service: Arc<dyn RpcService>,
        token: String,
        public_origin: Option<String>,
    ) -> anyhow::Result<Self> {
        anyhow::ensure!(
            token.len() >= 32,
            "browser access token must contain at least 32 characters"
        );
        if let Some(origin) = &public_origin {
            let parsed: axum::http::Uri = origin.parse()?;
            anyhow::ensure!(
                parsed.scheme_str() == Some("https")
                    && parsed
                        .authority()
                        .is_some_and(|a| !a.as_str().contains('@'))
                    && parsed.path() == "/"
                    && parsed.query().is_none()
                    && !origin.ends_with('/'),
                "public origin must be an HTTPS origin without a trailing slash"
            );
        }
        Ok(Self {
            service,
            pairings: None,
            managed: None,
            pair_requests: None,
            paired_slots: Arc::new(tokio::sync::Semaphore::new(64)),
            paired_sessions: Arc::default(),
            owns_sessions: true,
            advertised_routes: tokio::sync::watch::channel(vec![]).1,
            token: token.into(),
            secure_transport: public_origin.is_some(),
            public_origin,
            shutdown: tokio_util::sync::CancellationToken::new(),
            connections: tokio_util::task::TaskTracker::new(),
        })
    }

    /// Share the runtime owner's cancellation authority with upgraded sessions.
    pub fn with_shutdown_token(mut self, token: tokio_util::sync::CancellationToken) -> Self {
        self.shutdown = token;
        self
    }

    /// Share one admission budget across direct listeners and outbound relay.
    pub fn with_pairing_slots(mut self, slots: Arc<tokio::sync::Semaphore>) -> Self {
        self.paired_slots = slots;
        self
    }

    /// Let a session opened through this server continue through another.
    pub fn with_paired_sessions(mut self, sessions: Arc<PairedSessions>) -> Self {
        self.paired_sessions = sessions;
        self.owns_sessions = false;
        self
    }

    /// Addresses paired clients can learn and try for this host.
    pub fn with_advertised_routes(
        mut self,
        routes: tokio::sync::watch::Receiver<Vec<zuse_remote::Route>>,
    ) -> Self {
        self.advertised_routes = routes;
        self
    }

    pub fn with_pairings(
        mut self,
        authority: zuse_remote::authority::Authority,
        device_id: impl Into<String>,
    ) -> Self {
        self.pairings = Some((authority, device_id.into()));
        self
    }

    /// Let devices on this host's networks ask to connect without a code.
    pub fn with_pair_requests(mut self, requests: Arc<dyn pair_requests::PairRequests>) -> Self {
        self.pair_requests = Some(requests);
        self
    }

    pub fn with_managed_authority(mut self, authority: Arc<dyn managed::Authority>) -> Self {
        self.managed = Some(authority);
        self
    }

    pub fn load_or_create_token(directory: &std::path::Path) -> anyhow::Result<String> {
        access_token::load_or_create(directory)
    }

    pub fn random_token() -> String {
        format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        )
    }

    pub fn router(self, assets: PathBuf) -> Router {
        let router = Router::new()
            .route(
                "/health",
                get(|| async { Json(serde_json::json!({"status":"ok", "service":"zuse"})) }),
            )
            .route("/api/session", post(unlock).delete(lock))
            .route("/api/session/check", post(session_status))
            .route("/api/rpc", get(socket))
            .route("/api/paired-rpc/{pair_id}", get(paired::upgrade))
            .route("/api/account-rpc", get(managed::upgrade))
            .route("/api/control", get(control_socket))
            .route("/api/attachments", post(upload))
            .fallback_service(assets::router(assets))
            .with_state(self);
        app_headers(router)
    }

    pub async fn serve(self, listener: TcpListener, assets: PathBuf) -> anyhow::Result<()> {
        self.serve_with_shutdown(listener, assets, None, async {
            let _ = shutdown_signal().await;
        })
        .await
    }

    pub async fn serve_tls(
        self,
        listener: TcpListener,
        assets: PathBuf,
        tls: TlsConfig,
    ) -> anyhow::Result<()> {
        self.serve_with_shutdown(listener, assets, Some(tls), async {
            let _ = shutdown_signal().await;
        })
        .await
    }

    /// Embed the browser server with the host's shutdown authority. Cancelling
    /// the host also closes upgraded sockets and their RPC subscriptions.
    pub async fn serve_with_shutdown<F>(
        mut self,
        listener: TcpListener,
        assets: PathBuf,
        tls: Option<TlsConfig>,
        signal: F,
    ) -> anyhow::Result<()>
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        if let Some(authority) = &self.managed {
            authority.listener_opened(listener.local_addr()?, tls.is_none(), self.shutdown.clone());
        }
        self.secure_transport |= tls.is_some();
        let shutdown = self.shutdown.clone();
        let _guard = shutdown.clone().drop_guard();
        let connections = self.connections.clone();
        let (owns_sessions, sessions) = (self.owns_sessions, self.paired_sessions.clone());
        let signal = async move {
            signal.await;
            shutdown.cancel();
        };
        let router = self.router(assets);
        match tls {
            Some(tls) => {
                axum::serve(tls::Listener::new(listener, tls), router)
                    .with_graceful_shutdown(signal)
                    .await?
            }
            None => {
                axum::serve(listener.tap_io(no_delay), router)
                    .with_graceful_shutdown(signal)
                    .await?
            }
        }
        connections.close();
        connections.wait().await;
        if owns_sessions {
            sessions.close();
        }
        Ok(())
    }

    /// Serve encrypted paired RPC alone, to private network peers only. There
    /// are no application files or cookie sessions on this listener, which is
    /// what lets a LAN or tailnet device reach it without TLS.
    pub async fn serve_paired_only<F>(self, listener: TcpListener, signal: F) -> anyhow::Result<()>
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        self.serve_private(listener, None, None, None, signal).await
    }

    /// [`Self::serve_paired_only`], admitting only private peers `allow` accepts, so a host can
    /// offer its local network without its tailnet or the other way round.
    pub async fn serve_paired_only_from<F>(
        self,
        listener: TcpListener,
        allow: PeerFilter,
        signal: F,
    ) -> anyhow::Result<()>
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        self.serve_private(listener, None, None, Some(allow), signal)
            .await
    }

    /// Serve the browser app beside paired RPC, to private network peers only.
    /// There is no owner token or cookie session here, so a browser still needs
    /// a pairing link. The app only runs in a secure context, which is why a
    /// LAN listener needs `tls`; a loopback proxy can supply HTTPS instead.
    pub async fn serve_paired_app<F>(
        self,
        listener: TcpListener,
        assets: PathBuf,
        tls: Option<TlsConfig>,
        signal: F,
    ) -> anyhow::Result<()>
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        self.serve_private(listener, Some(assets), tls, None, signal)
            .await
    }

    async fn serve_private<F>(
        self,
        listener: TcpListener,
        assets: Option<PathBuf>,
        tls: Option<TlsConfig>,
        allow: Option<PeerFilter>,
        signal: F,
    ) -> anyhow::Result<()>
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        let shutdown = self.shutdown.clone();
        let _guard = shutdown.clone().drop_guard();
        let connections = self.connections.clone();
        let signal = async move {
            signal.await;
            shutdown.cancel();
        };
        let mut router = Router::new().route("/api/paired-rpc/{pair_id}", get(paired::upgrade));
        if self.pair_requests.is_some() {
            router = router
                .route("/.well-known/zuse/host", get(pair_requests::host))
                .route("/api/pair-requests", post(pair_requests::request))
                .route(
                    "/api/pair-requests/{id}",
                    get(pair_requests::status).delete(pair_requests::withdraw),
                );
        }
        let serves_app = assets.is_some();
        if let Some(assets) = assets {
            router = router
                .route("/api/session/check", post(no_owner_session))
                .fallback_service(assets::router(assets));
        }
        let mut router = router.with_state(self);
        if serves_app {
            router = app_headers(router);
        }
        match tls {
            Some(tls) => {
                axum::serve(
                    PrivatePeers(tls::Listener::new(listener, tls), allow),
                    router.into_make_service_with_connect_info::<PeerAddress>(),
                )
                .with_graceful_shutdown(signal)
                .await?
            }
            None => {
                axum::serve(
                    PrivatePeers(listener.tap_io(no_delay), allow),
                    router.into_make_service_with_connect_info::<PeerAddress>(),
                )
                .with_graceful_shutdown(signal)
                .await?
            }
        }
        connections.close();
        connections.wait().await;
        Ok(())
    }

    fn valid_token(&self, token: &str) -> bool {
        self.token.as_bytes().ct_eq(token.as_bytes()).into()
    }

    fn authorized(&self, headers: &HeaderMap) -> bool {
        if let Some(value) = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
        {
            return self.valid_token(value);
        }
        headers
            .get(header::COOKIE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|cookies| {
                cookies
                    .split(';')
                    .filter_map(|v| v.trim().strip_prefix("zuse_session="))
                    .any(|token| self.valid_token(token))
            })
    }

    fn valid_origin(&self, headers: &HeaderMap) -> bool {
        let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else {
            return false;
        };
        if let Some(expected) = &self.public_origin {
            return origin == expected;
        }
        let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
            return false;
        };
        let scheme = if self.secure_transport {
            "https"
        } else {
            "http"
        };
        origin == format!("{scheme}://{host}")
    }

    fn cookie(&self, value: &str) -> String {
        let secure = if self.secure_transport {
            "; Secure"
        } else {
            ""
        };
        format!("zuse_session={value}; Path=/; HttpOnly; SameSite=Strict{secure}")
    }
}

/// Shared memory in the browser app depends on the cross-origin isolation pair.
fn app_headers(router: Router) -> Router {
    router
        .layer(SetResponseHeaderLayer::overriding(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::REFERRER_POLICY,
            HeaderValue::from_static("no-referrer"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::HeaderName::from_static("cross-origin-opener-policy"),
            HeaderValue::from_static("same-origin"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::HeaderName::from_static("cross-origin-embedder-policy"),
            HeaderValue::from_static("require-corp"),
        ))
}

/// Tells the app this listener has no owner session to unlock.
async fn no_owner_session() -> Response {
    (
        [(header::CACHE_CONTROL, "no-store")],
        StatusCode::UNAUTHORIZED,
    )
        .into_response()
}

/// Decides whether a private peer may connect, by its address.
pub type PeerFilter = std::sync::Arc<dyn Fn(std::net::IpAddr) -> bool + Send + Sync>;

/// Accepts private network peers only, for any transport on top of TCP.
struct PrivatePeers<L>(L, Option<PeerFilter>);
impl<L> axum::serve::Listener for PrivatePeers<L>
where
    L: axum::serve::Listener<Addr = std::net::SocketAddr>,
{
    type Io = L::Io;
    type Addr = std::net::SocketAddr;
    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            let (io, peer) = self.0.accept().await;
            let ip = peer.ip().to_canonical();
            if zuse_remote::routes::is_private_host(&ip.to_string())
                && self.1.as_ref().is_none_or(|allow| allow(ip))
            {
                return (io, peer);
            }
        }
    }
    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        self.0.local_addr()
    }
}

/// The address of the peer behind a request on a private listener.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PeerAddress(pub std::net::SocketAddr);
impl<L> axum::extract::connect_info::Connected<axum::serve::IncomingStream<'_, PrivatePeers<L>>>
    for PeerAddress
where
    L: axum::serve::Listener<Addr = std::net::SocketAddr>,
{
    fn connect_info(stream: axum::serve::IncomingStream<'_, PrivatePeers<L>>) -> Self {
        Self(*stream.remote_addr())
    }
}

#[derive(Deserialize)]
struct Unlock {
    token: String,
}

async fn unlock(
    State(server): State<BrowserServer>,
    headers: HeaderMap,
    Json(input): Json<Unlock>,
) -> Response {
    if !server.valid_origin(&headers) || !server.valid_token(&input.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    (
        [(header::SET_COOKIE, server.cookie(&input.token))],
        Json(serde_json::json!({"authenticated":true})),
    )
        .into_response()
}

async fn lock(State(server): State<BrowserServer>, headers: HeaderMap) -> Response {
    if !server.valid_origin(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    (
        [(
            header::SET_COOKIE,
            format!("{}; Max-Age=0", server.cookie("")),
        )],
        StatusCode::NO_CONTENT,
    )
        .into_response()
}

async fn session_status(State(server): State<BrowserServer>, headers: HeaderMap) -> Response {
    let status = if server.authorized(&headers) && server.valid_origin(&headers) {
        StatusCode::NO_CONTENT
    } else {
        StatusCode::UNAUTHORIZED
    };
    ([(header::CACHE_CONTROL, "no-store")], status).into_response()
}

async fn socket(
    State(server): State<BrowserServer>,
    Query(options): Query<BrowserRpcOptions>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if !server.authorized(&headers) || !server.valid_origin(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let connections = server.connections.clone();
    ws.max_message_size(2 * 1024 * 1024)
        .on_upgrade(move |socket| {
            connections.track_future(browser_socket(
                server,
                socket,
                options.compression(),
                options.rpc_progress,
            ))
        })
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BrowserRpcOptions {
    pub(crate) rpc_compression: Option<String>,
    #[serde(default)]
    pub(crate) rpc_progress: bool,
}

impl BrowserRpcOptions {
    pub(crate) fn compression(&self) -> browser_io::Compression {
        match self.rpc_compression.as_deref() {
            Some("deflate-stream-v1") => browser_io::Compression::DeflateStream,
            Some("gzip-v1") => browser_io::Compression::Gzip,
            _ => browser_io::Compression::None,
        }
    }
}

async fn browser_socket(
    server: BrowserServer,
    socket: axum::extract::ws::WebSocket,
    compression: browser_io::Compression,
    transfer_notices: bool,
) {
    // An upgrade completing after listener shutdown must not start RPC work.
    if server.shutdown.is_cancelled() {
        return;
    }
    rpc_socket(
        server.service,
        socket,
        server.shutdown.cancelled_owned(),
        compression,
        transfer_notices,
    )
    .await;
}

pub(crate) async fn rpc_socket(
    service: Arc<dyn RpcService>,
    socket: axum::extract::ws::WebSocket,
    closed: impl std::future::Future<Output = ()>,
    compression: browser_io::Compression,
    transfer_notices: bool,
) {
    let (writer, reader) = socket.split();
    let (out_tx, out_rx) = mpsc::channel::<zuse_rpc::OutputFrame>(SOCKET_OUTPUT_CAPACITY);
    let (in_tx, in_rx) = mpsc::channel::<String>(16);
    let dispatch = tokio_util::task::AbortOnDropHandle::new(tokio::spawn(
        zuse_rpc::serve_connection_bounded(service, out_tx, in_rx, SOCKET_OUTPUT_BYTES),
    ));
    tokio::select! { biased;
        _ = closed => {},
        _ = browser_io::exchange(writer, reader, out_rx, in_tx, compression, transfer_notices) => {},
    }
    dispatch.abort();
    let _ = dispatch.await;
}

/// Control clients authenticate every operation inside its envelope. Browser
/// cookies never grant access to this endpoint and raw engine methods are denied.
struct ControlOnly(Arc<dyn RpcService>);
#[async_trait::async_trait]
impl RpcService for ControlOnly {
    async fn handle(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
        if method != "ControlCall" {
            return Err(zuse_rpc::RpcError::Capability(
                "control.unauthorized".into(),
            ));
        }
        self.0.handle(method, params).await
    }
}
async fn control_socket(State(server): State<BrowserServer>, ws: WebSocketUpgrade) -> Response {
    let connections = server.connections.clone();
    ws.max_message_size(2 * 1024 * 1024)
        .on_upgrade(move |socket| connections.track_future(control_connection(server, socket)))
        .into_response()
}

async fn control_connection(server: BrowserServer, socket: axum::extract::ws::WebSocket) {
    if server.shutdown.is_cancelled() {
        return;
    }
    let (writer, reader) = socket.split();
    let (out, outgoing) = mpsc::channel::<zuse_rpc::OutputFrame>(SOCKET_OUTPUT_CAPACITY);
    let (incoming, inbound) = mpsc::channel::<String>(16);
    let dispatch =
        tokio_util::task::AbortOnDropHandle::new(tokio::spawn(zuse_rpc::serve_connection_bounded(
            Arc::new(ControlOnly(server.service)),
            out,
            inbound,
            SOCKET_OUTPUT_BYTES,
        )));
    // SDK callers keep the per-operation authorization wrapper. Sharing the
    // byte budget and duplex pump also keeps Stop readable during large replies.
    tokio::select! { biased;
        _ = server.shutdown.cancelled() => {},
        _ = browser_io::exchange(writer, reader, outgoing, incoming, browser_io::Compression::None, false) => {},
    }
    dispatch.abort();
    let _ = dispatch.await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;
    use zuse_rpc::{RpcError, RpcReply};

    struct FixtureService;
    #[async_trait::async_trait]
    impl RpcService for FixtureService {
        async fn handle(&self, _: &str, _: serde_json::Value) -> Result<RpcReply, RpcError> {
            RpcReply::value(&serde_json::json!({"fixture":true}))
        }
    }

    pub(super) fn server() -> BrowserServer {
        BrowserServer::new(Arc::new(FixtureService), "a".repeat(64), None).unwrap()
    }

    #[tokio::test]
    async fn control_transport_never_forwards_raw_engine_operations() {
        let service = ControlOnly(Arc::new(FixtureService));
        assert!(matches!(
            service.handle("Mutate", serde_json::json!({})).await,
            Err(RpcError::Capability(_))
        ));
        assert!(
            service
                .handle("ControlCall", serde_json::json!({"method":"ControlInfo"}))
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn cross_origin_unlock_never_sets_an_authenticated_cookie() {
        let app = server().router(PathBuf::from("missing-fixture-assets"));
        let request = Request::builder()
            .method("POST")
            .uri("/api/session")
            .header("host", "127.0.0.1:27656")
            .header("origin", "https://attacker.example")
            .header("content-type", "application/json")
            .body(Body::from(
                serde_json::json!({"token":"a".repeat(64)}).to_string(),
            ))
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert!(!response.headers().contains_key(header::SET_COOKIE));
    }

    #[tokio::test]
    async fn authenticated_same_origin_unlock_issues_http_only_cookie() {
        let app = server().router(PathBuf::from("missing-fixture-assets"));
        let request = Request::builder()
            .method("POST")
            .uri("/api/session")
            .header("host", "127.0.0.1:27656")
            .header("origin", "http://127.0.0.1:27656")
            .header("content-type", "application/json")
            .body(Body::from(
                serde_json::json!({"token":"a".repeat(64)}).to_string(),
            ))
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
        assert!(cookie.contains("HttpOnly; SameSite=Strict"));
        assert_eq!(
            response.headers()["cross-origin-opener-policy"],
            "same-origin"
        );
        assert_eq!(
            response.headers()["cross-origin-embedder-policy"],
            "require-corp"
        );
    }

    #[test]
    fn a_valid_cookie_does_not_authorize_a_different_origin() {
        let server = server();
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, "127.0.0.1:27656".parse().unwrap());
        headers.insert(header::ORIGIN, "https://attacker.example".parse().unwrap());
        headers.insert(
            header::COOKIE,
            format!("zuse_session={}", "a".repeat(64)).parse().unwrap(),
        );
        assert!(server.authorized(&headers));
        assert!(!server.valid_origin(&headers));
    }
}

#[derive(Deserialize)]
struct UploadName {
    name: String,
}

/// Raw file bytes are staged through the same bounded upload ledger as native
/// clients. Keep chunks aligned so concatenating their base64 is lossless.
async fn upload(
    State(server): State<BrowserServer>,
    Query(input): Query<UploadName>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    use zuse_protocol::methods;
    if !server.authorized(&headers) || !server.valid_origin(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if input.name.is_empty() || input.name.len() > 1024 {
        return (StatusCode::BAD_REQUEST, "Invalid filename").into_response();
    }
    let id = uuid::Uuid::new_v4().to_string();
    let mut data = body.into_data_stream();
    let mut carry = Vec::new();
    let mut total = 0usize;
    let mut seq = 0u64;
    while let Some(chunk) = data.next().await {
        let Ok(chunk) = chunk else {
            return StatusCode::BAD_REQUEST.into_response();
        };
        total = total.saturating_add(chunk.len());
        if total > 32 * 1024 * 1024 {
            return StatusCode::PAYLOAD_TOO_LARGE.into_response();
        }
        carry.extend_from_slice(&chunk);
        while carry.len() >= 196608 {
            let bytes = carry.drain(..196608).collect::<Vec<_>>();
            if server
                .service
                .handle(
                    methods::UPLOAD_CHUNK,
                    serde_json::json!({"uploadId":id,"data":STANDARD.encode(bytes),"seq":seq}),
                )
                .await
                .is_err()
            {
                return (StatusCode::BAD_GATEWAY, "Upload failed").into_response();
            }
            seq += 1;
        }
    }
    if !carry.is_empty() || seq == 0 {
        if server
            .service
            .handle(
                methods::UPLOAD_CHUNK,
                serde_json::json!({"uploadId":id,"data":STANDARD.encode(carry),"seq":seq}),
            )
            .await
            .is_err()
        {
            return (StatusCode::BAD_GATEWAY, "Upload failed").into_response();
        }
    }
    match server
        .service
        .handle(
            methods::UPLOAD_COMMIT,
            serde_json::json!({"uploadId":id,"fileName":input.name}),
        )
        .await
    {
        Ok(zuse_rpc::RpcReply::Value(value)) => Json(value).into_response(),
        _ => (StatusCode::BAD_GATEWAY, "Could not commit attachment").into_response(),
    }
}

#[cfg(test)]
mod upload_tests {
    use super::*;
    use async_trait::async_trait;
    use axum::http::Request;
    use std::sync::Mutex;
    use tower::ServiceExt;
    use zuse_rpc::{RpcError, RpcReply};

    #[derive(Default)]
    struct UploadLedger {
        chunks: Mutex<Vec<(u64, String)>>,
        committed: Mutex<Option<Vec<u8>>>,
    }
    #[async_trait]
    impl RpcService for UploadLedger {
        async fn handle(
            &self,
            method: &str,
            params: serde_json::Value,
        ) -> Result<RpcReply, RpcError> {
            match method {
                zuse_protocol::methods::UPLOAD_CHUNK => {
                    self.chunks.lock().unwrap().push((
                        params["seq"].as_u64().unwrap(),
                        params["data"].as_str().unwrap().into(),
                    ));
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
}

/// Drain the engine on service-manager termination as well as interactive exit.
async fn shutdown_signal() -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        tokio::select! { result=tokio::signal::ctrl_c()=>result, _=terminate.recv()=>Ok(()) }
    }
    #[cfg(not(unix))]
    {
        tokio::signal::ctrl_c().await
    }
}
