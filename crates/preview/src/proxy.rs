//! HTTP/1 reverse proxy. Hyper owns HTTP framing; upgrades carry their original
//! bytes through the same multiplexed stream, including WebSocket close frames.
use crate::{
    catalog::Catalog,
    mux::{Mux, Stream},
    peer::Peers,
};
use bytes::Bytes;
use http_body_util::{BodyExt, Full, combinators::UnsyncBoxBody};
use hyper::{
    Request, Response, StatusCode,
    body::Incoming,
    header::{self, HeaderMap, HeaderValue},
};
use hyper_util::rt::TokioIo;
use std::{convert::Infallible, sync::Arc};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use zuse_protocol::PreviewService;

type Body = UnsyncBoxBody<Bytes, hyper::Error>;
/// Apps a cloud preview may expose: never privileged ports, Zuse's own
/// listeners or this process.
pub fn cloud_eligible(service: &PreviewService) -> bool {
    service.port >= 1024
        && !matches!(service.port, 7331 | 27665 | 27666 | 27667)
        && service.pid != std::process::id()
}
fn tunnel_slot() -> anyhow::Result<tokio::sync::SemaphorePermit<'static>> {
    static TUNNELS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(128);
    Ok(TUNNELS.try_acquire()?)
}
#[derive(Clone)]
pub struct Router {
    pub catalog: Catalog,
    pub local: Mux,
    pub peers: Peers,
}
impl Router {
    async fn open(&self, device: &str, service: &str, websocket: bool) -> anyhow::Result<Stream> {
        if device == self.catalog.device_id() {
            self.local.open(service, websocket).await
        } else {
            self.peers.open(device, service, websocket).await
        }
    }
    /// WebKit on older macOS releases delegates `.localhost` DNS to the OS.
    /// Its per-domain CONNECT proxy reaches this same loopback HTTP listener
    /// without a hosts-file entry. Targets are catalog names at our port only.
    async fn connect_loopback(
        &self,
        mut request: Request<Incoming>,
    ) -> anyhow::Result<Response<Body>> {
        let authority = request
            .uri()
            .authority()
            .ok_or_else(|| anyhow::anyhow!("invalid preview CONNECT"))?;
        let port = self.catalog.snapshot().proxy_port;
        anyhow::ensure!(
            authority.port_u16() == Some(port)
                && self
                    .catalog
                    .by_hostname(&authority.host().to_ascii_lowercase())
                    .is_some(),
            "unknown preview CONNECT target"
        );
        let permit = tunnel_slot()?;
        let lifecycle = self.local.clone();
        let mut socket =
            tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).await?;
        let upgrade = hyper::upgrade::on(&mut request);
        tokio::spawn(async move {
            let _permit = permit;
            tokio::select! { _ = lifecycle.closed() => {}, _ = async {
                if let Ok(browser) = upgrade.await {
                    let _ = tokio::io::copy_bidirectional(&mut TokioIo::new(browser), &mut socket).await;
                }
            } => {} }
        });
        Ok(Response::new(
            Full::new(Bytes::new())
                .map_err(|never: Infallible| match never {})
                .boxed_unsync(),
        ))
    }
    /// The one app this cloud ingress serves, while its link and the caller's
    /// Access session last.
    fn cloud_target(
        &self,
        id: &str,
        authority: &hyper::http::uri::Authority,
        headers: &HeaderMap,
    ) -> anyhow::Result<(PreviewService, tokio::time::Instant)> {
        let service = self
            .catalog
            .local_route(id)
            .ok_or_else(|| anyhow::anyhow!("Cloud preview is not running"))?
            .service;
        anyhow::ensure!(cloud_eligible(&service), "cloud preview target is reserved");
        let (url, access) = self
            .catalog
            .cloud_link(id)
            .ok_or_else(|| anyhow::anyhow!("Cloud preview authorization expired"))?;
        anyhow::ensure!(
            reqwest::Url::parse(&url)?.host_str() == Some(authority.host())
                && authority.port_u16().unwrap_or(443) == 443,
            "incorrect cloud preview hostname"
        );
        let expires = cloud_authorization(headers, &access)?;
        self.catalog.record_cloud_activity(id);
        Ok((service, expires))
    }
    async fn request(
        &self,
        mut request: Request<Incoming>,
        cloud_service: Option<&str>,
    ) -> anyhow::Result<Response<Body>> {
        if request.method() == hyper::Method::CONNECT {
            anyhow::ensure!(cloud_service.is_none(), "preview CONNECT is local only");
            return self.connect_loopback(request).await;
        }
        anyhow::ensure!(
            request.uri().scheme().is_none(),
            "only origin-form HTTP requests are supported"
        );
        let host = request
            .headers()
            .get(header::HOST)
            .and_then(|h| h.to_str().ok())
            .ok_or_else(|| anyhow::anyhow!("missing preview hostname"))?
            .to_ascii_lowercase();
        anyhow::ensure!(!host.contains('@'), "invalid preview hostname");
        let authority: hyper::http::uri::Authority = host.parse()?;
        let (service, scheme, expires) = match cloud_service {
            Some(id) => {
                let (service, expires) = self.cloud_target(id, &authority, request.headers())?;
                (service, "https", Some(expires))
            }
            None => {
                anyhow::ensure!(
                    authority.port_u16().unwrap_or(80) == self.catalog.snapshot().proxy_port,
                    "incorrect preview proxy port"
                );
                let service = self.catalog.by_hostname(authority.host()).ok_or_else(|| {
                    anyhow::anyhow!(
                        "This preview is not running. Start the project's dev server and try again."
                    )
                })?;
                (service, "http", None)
            }
        };
        let upgrade = request
            .headers()
            .get(header::UPGRADE)
            .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"websocket"))
            && connection_has(request.headers(), "upgrade");
        let tunnel_permit = upgrade.then(tunnel_slot).transpose()?;
        let browser_upgrade = upgrade.then(|| hyper::upgrade::on(&mut request));
        let upstream_host = format!("localhost:{}", service.port);
        let preview_origin = format!("{scheme}://{host}");
        // Preserve the browser's origin and authority together. In particular,
        // Next.js Server Actions compare Origin with X-Forwarded-Host; rewriting
        // only Origin to the ephemeral backend would reject valid submissions.
        // Cloud apps receive a loopback Host so dev-server allowlists accept it.
        strip_hop_headers(request.headers_mut(), upgrade);
        if cloud_service.is_some() {
            strip_access_headers(request.headers_mut());
        }
        let headers = request.headers_mut();
        headers.insert(
            header::HOST,
            HeaderValue::from_str(if cloud_service.is_some() {
                &upstream_host
            } else {
                &host
            })?,
        );
        headers.insert("x-forwarded-host", HeaderValue::from_str(&host)?);
        headers.insert("x-forwarded-proto", HeaderValue::from_static(scheme));
        // Never pass client-supplied proxy credentials to a project server.
        headers.remove(header::PROXY_AUTHORIZATION);
        let stream = self.open(&service.device_id, &service.id, upgrade).await?;
        let (mut sender, connection) =
            hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
        let connection = tokio::spawn(async move {
            tokio::select! { _ = expire_at(expires) => {}, _ = connection.with_upgrades() => {} }
        });
        // Aborting a disconnected browser's pending request tears down its
        // upstream mux stream too, even when no response headers arrive.
        let guard = AbortOnDrop(Some(connection.abort_handle()));
        let mut response = sender.send_request(request).await?;
        if cloud_service.is_some() {
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        }
        if response.status() == StatusCode::SWITCHING_PROTOCOLS {
            anyhow::ensure!(upgrade, "unsolicited server upgrade");
            let server_upgrade = hyper::upgrade::on(&mut response);
            let browser_upgrade = browser_upgrade.unwrap();
            let lifecycle = self.local.clone();
            tokio::spawn(async move {
                let _guard = guard;
                let _permit = tunnel_permit;
                tokio::select! { _ = lifecycle.closed() => {}, _ = expire_at(expires) => {}, _ = async {
                    if let Ok((browser, server)) = tokio::try_join!(browser_upgrade, server_upgrade) {
                        let _ = tokio::io::copy_bidirectional(&mut TokioIo::new(browser), &mut TokioIo::new(server)).await;
                    }
                } => {} }
            });
        } else {
            // The response body's guard aborts the connection on cancellation;
            // it is retained until the last streamed byte is consumed.
            let (mut parts, body) = response.into_parts();
            strip_hop_headers(&mut parts.headers, false);
            rewrite_location(&mut parts.headers, &upstream_host, &preview_origin);
            return Ok(Response::from_parts(
                parts,
                GuardedBody {
                    body,
                    _guard: guard,
                }
                .boxed_unsync(),
            ));
        }
        strip_hop_headers(response.headers_mut(), true);
        Ok(response.map(BodyExt::boxed_unsync))
    }
}
struct AbortOnDrop(Option<tokio::task::AbortHandle>);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        if let Some(task) = self.0.take() {
            task.abort();
        }
    }
}
struct GuardedBody {
    body: Incoming,
    _guard: AbortOnDrop,
}
impl hyper::body::Body for GuardedBody {
    type Data = Bytes;
    type Error = hyper::Error;
    fn poll_frame(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<hyper::body::Frame<Bytes>, Self::Error>>> {
        std::pin::Pin::new(&mut self.body).poll_frame(cx)
    }
    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }
    fn size_hint(&self) -> hyper::body::SizeHint {
        self.body.size_hint()
    }
}
fn connection_has(headers: &HeaderMap, token: &str) -> bool {
    headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|v| v.trim().eq_ignore_ascii_case(token))
}
fn strip_hop_headers(headers: &mut HeaderMap, upgrade: bool) {
    let nominated: Vec<String> = headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(|v| v.trim().to_ascii_lowercase())
        .collect();
    for name in nominated {
        if !(upgrade && name == "upgrade") {
            headers.remove(name);
        }
    }
    for name in [
        "connection",
        "keep-alive",
        "proxy-connection",
        "proxy-authenticate",
        "proxy-authorization",
        "te",
        "trailer",
        "transfer-encoding",
    ] {
        headers.remove(name);
    }
    if upgrade {
        headers.insert(header::CONNECTION, HeaderValue::from_static("upgrade"));
    } else {
        headers.remove(header::UPGRADE);
    }
}
fn rewrite_location(headers: &mut HeaderMap, upstream: &str, preview: &str) {
    if let Some(value) = headers.get(header::LOCATION).and_then(|v| v.to_str().ok()) {
        let prefix = format!("http://{upstream}");
        if let Some(path) = value.strip_prefix(&prefix).filter(|path| {
            path.is_empty()
                || path.starts_with('/')
                || path.starts_with('?')
                || path.starts_with('#')
        }) {
            if let Ok(value) = HeaderValue::from_str(&format!("{preview}{path}")) {
                headers.insert(header::LOCATION, value);
            }
        }
    }
}
fn error(message: String) -> Response<Body> {
    let mut response = Response::new(
        Full::new(Bytes::from(message))
            .map_err(|never: Infallible| match never {})
            .boxed_unsync(),
    );
    *response.status_mut() = StatusCode::BAD_GATEWAY;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
/// Bind both loopback families: `.localhost` commonly resolves to ::1 first.
/// Fail explicitly if another application owns the stable port.
pub async fn serve(
    router: Router,
    port: u16,
    stop: CancellationToken,
) -> anyhow::Result<(u16, Vec<tokio::task::JoinHandle<()>>)> {
    let v4 = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await?;
    let port = v4.local_addr()?.port();
    let mut sockets = vec![v4];
    match TcpListener::bind((std::net::Ipv6Addr::LOCALHOST, port)).await {
        Ok(v6) => sockets.push(v6),
        Err(error)
            if matches!(
                error.raw_os_error(),
                Some(libc::EAFNOSUPPORT | libc::EPROTONOSUPPORT | libc::EADDRNOTAVAIL)
            ) => {}
        Err(error) => return Err(error.into()),
    }
    Ok((port, serve_listeners(router, sockets, None, stop)))
}

/// Dedicated ingress for Cloudflare Tunnel. Host routing cannot select another app.
pub async fn serve_cloud(
    router: Router,
    service: String,
    stop: CancellationToken,
) -> anyhow::Result<u16> {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
    let port = listener.local_addr()?.port();
    serve_listeners(router, vec![listener], Some(service), stop);
    Ok(port)
}

fn serve_listeners(
    router: Router,
    sockets: Vec<TcpListener>,
    cloud_service: Option<String>,
    stop: CancellationToken,
) -> Vec<tokio::task::JoinHandle<()>> {
    let slots = Arc::new(tokio::sync::Semaphore::new(128));
    let mut listeners = Vec::new();
    for listener in sockets {
        let router = router.clone();
        let cloud_service = cloud_service.clone();
        let stop = stop.clone();
        let slots = slots.clone();
        listeners.push(tokio::spawn(async move {
            loop {
                let accepted = tokio::select! { _ = stop.cancelled() => break, result = listener.accept() => result };
                let Ok((socket, _)) = accepted else { break; };
                let Ok(permit) = slots.clone().try_acquire_owned() else { drop(socket); continue; };
                let router = router.clone(); let stop = stop.clone(); let cloud_service = cloud_service.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    let service = hyper::service::service_fn(move |request| {
                        let router = router.clone();
                        let cloud_service = cloud_service.clone();
                        async move { Ok::<_, Infallible>(router.request(request, cloud_service.as_deref()).await.unwrap_or_else(|e| error(e.to_string()))) }
                    });
                    let mut builder = hyper::server::conn::http1::Builder::new();
                    builder.timer(hyper_util::rt::TokioTimer::new()).header_read_timeout(std::time::Duration::from_secs(15));
                    tokio::select! { _ = stop.cancelled() => {}, _ = builder.serve_connection(TokioIo::new(socket), service).with_upgrades() => {} }
                });
            }
        }));
    }
    listeners
}

fn strip_access_headers(headers: &mut HeaderMap) {
    let names: Vec<_> = headers
        .keys()
        .filter(|name| {
            name.as_str().starts_with("cf-access-")
                || name.as_str() == "forwarded"
                || name.as_str().starts_with("x-forwarded-")
        })
        .cloned()
        .collect();
    for name in names {
        headers.remove(name);
    }
    let cookies: Vec<_> = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter(|v| {
            v.trim()
                .split_once('=')
                .is_some_and(|(name, _)| !name.trim().eq_ignore_ascii_case("CF_Authorization"))
        })
        .map(str::trim)
        .map(str::to_owned)
        .collect();
    headers.remove(header::COOKIE);
    if !cookies.is_empty()
        && let Ok(value) = HeaderValue::from_str(&cookies.join("; "))
    {
        headers.insert(header::COOKIE, value);
    }
}

async fn expire_at(deadline: Option<tokio::time::Instant>) {
    if let Some(deadline) = deadline {
        tokio::time::sleep_until(deadline).await;
    } else {
        std::future::pending::<()>().await;
    }
}

// cloudflared verifies the signature before this loopback ingress. Check the
// current resource audience here too, so an old Access session cannot retain a grant.
fn cloud_authorization(
    headers: &HeaderMap,
    scope: &zuse_protocol::cloud_previews::AccessScope,
) -> anyhow::Result<tokio::time::Instant> {
    use base64::Engine as _;
    let token = headers
        .get("cf-access-jwt-assertion")
        .and_then(|v| v.to_str().ok())
        .filter(|v| v.len() <= 16384)
        .ok_or_else(|| anyhow::anyhow!("Cloud preview sign-in required"))?;
    let parts: Vec<_> = token.split('.').collect();
    anyhow::ensure!(
        parts.len() == 3 && !parts[2].is_empty(),
        "Invalid preview identity"
    );
    let header: serde_json::Value = serde_json::from_slice(
        &base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(parts[0])?,
    )?;
    let claims: serde_json::Value = serde_json::from_slice(
        &base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(parts[1])?,
    )?;
    let now = chrono::Utc::now().timestamp();
    let expires = claims["exp"]
        .as_i64()
        .filter(|v| *v > now)
        .ok_or_else(|| anyhow::anyhow!("Preview sign-in expired"))?;
    anyhow::ensure!(
        header["alg"] == "RS256"
            && claims["type"] == "app"
            && claims["iss"] == scope.issuer
            && claims["nbf"].as_i64().is_none_or(|v| v <= now)
            && claims["aud"]
                .as_array()
                .is_some_and(|aud| aud.iter().any(|value| value == &scope.audience))
            && claims["custom"]["sub"]
                .as_str()
                .is_some_and(|actor| scope.subjects.iter().any(|allowed| allowed == actor)),
        "Preview access denied"
    );
    Ok(tokio::time::Instant::now()
        + std::time::Duration::from_secs((expires - now).min(3600) as u64))
}
