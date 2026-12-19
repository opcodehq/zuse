//! Happy-eyeballs WebSocket dialing (RFC 8305, simplified).
//!
//! `tokio_tungstenite::connect_async` tries resolved addresses SEQUENTIALLY
//! with no per-address bound, so a network that advertises IPv6 but blackholes
//! it (captive portals, airplane wifi) hangs the first SYN until the caller's
//! whole-dial timeout — and the retry repeats the identical order, so the
//! socket never comes up at all. Browsers (and this codebase's reqwest stack
//! via hyper-util) race address families and connect fine on the same network;
//! every WebSocket dial goes through here so they behave the same way:
//! resolve, interleave v6/v4, start one TCP attempt every [`STAGGER`] (or
//! immediately when the previous attempt fails), first connected stream wins
//! and the losers are dropped mid-flight.
//!
//! The winner also gets `TCP_NODELAY` — the protocols upstairs exchange
//! back-to-back small frames (join → eph-join, ack → push) that Nagle would
//! pointlessly pair with delayed ACKs.

use std::collections::VecDeque;
use std::io;
use std::net::SocketAddr;
use std::time::Duration;

use base64::Engine as _;
use futures::stream::{FuturesUnordered, StreamExt};
use std::collections::HashMap;
use std::future::Future;
use std::net::IpAddr;
use std::sync::{OnceLock, RwLock};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::MaybeTlsStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::error::{Error as WsError, UrlError};
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

/// Delay before starting the next address attempt while one is still pending
/// (RFC 8305 §5's "Connection Attempt Delay"; 250ms is its recommended value).
const STAGGER: Duration = Duration::from_millis(250);

pub type WsStream = crate::socket::Connection<MaybeTlsStream<crate::socket::ProgressIo<TcpStream>>>;

/// Dial `url` (ws/wss) with happy-eyeballs TCP racing, then run TLS + the
/// WebSocket handshake on the winning stream. A success also broadcasts
/// [`crate::wake::notify_online`] so sibling sockets waiting out a reconnect
/// backoff redial immediately instead of sleeping through the recovery.
pub async fn connect_ws(url: &str) -> Result<WsStream, WsError> {
    connect_ws_with_config(url, None).await
}

/// [`connect_ws`] for callers with their own request headers or frame limits.
pub async fn connect_ws_with_config<R: IntoClientRequest>(
    request: R,
    config: Option<WebSocketConfig>,
) -> Result<WsStream, WsError> {
    let request = request.into_client_request()?;
    // Bound DNS, all TCP attempts, TLS and HTTP upgrade together. Some
    // callers (notably the host relay) have no outer connection deadline.
    tokio::time::timeout(Duration::from_secs(20), connect_ws_inner(request, config))
        .await
        .map_err(|_| {
            WsError::Io(io::Error::new(
                io::ErrorKind::TimedOut,
                "WebSocket dial timed out",
            ))
        })?
}

/// Loopback HTTP CONNECT proxy exposed by Zuse's embedded `tsnet` node.
/// When configured, WebSocket dials targeting tailnet hosts tunnel through
/// this proxy instead of relying on a system-wide Tailscale daemon.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TailnetProxyConfig {
    pub addr: String,
    pub user: String,
    pub pass: String,
}

static TAILNET_PROXIES: OnceLock<RwLock<HashMap<String, TailnetProxyConfig>>> = OnceLock::new();

tokio::task_local! {
    static SCOPED_TAILNET_PROXY: Option<TailnetProxyConfig>;
}

/// Runs `fut` with an explicit profile-scoped embedded Tailscale proxy.
pub async fn with_tailnet_proxy<F: Future>(proxy: Option<TailnetProxyConfig>, fut: F) -> F::Output {
    SCOPED_TAILNET_PROXY.scope(proxy, fut).await
}

/// Registers or removes the embedded Tailscale proxy for a specific profile ID.
/// Multiple profiles running in the same process never overwrite or clear each other.
pub fn set_profile_tailnet_proxy(profile_id: &str, config: Option<TailnetProxyConfig>) {
    let lock = TAILNET_PROXIES.get_or_init(|| RwLock::new(HashMap::new()));
    let mut map = lock.write().unwrap_or_else(|e| e.into_inner());
    match config {
        Some(cfg) => {
            map.insert(profile_id.to_owned(), cfg);
        }
        None => {
            map.remove(profile_id);
        }
    }
}

pub fn tailnet_proxy_for_profile(profile_id: &str) -> Option<TailnetProxyConfig> {
    TAILNET_PROXIES
        .get()?
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(profile_id)
        .cloned()
}

pub fn set_tailnet_proxy(config: Option<TailnetProxyConfig>) {
    set_profile_tailnet_proxy("", config);
}

pub fn tailnet_proxy() -> Option<TailnetProxyConfig> {
    if let Ok(scoped) = SCOPED_TAILNET_PROXY.try_with(Clone::clone) {
        return scoped;
    }
    let map = TAILNET_PROXIES
        .get()?
        .read()
        .unwrap_or_else(|e| e.into_inner());
    // When multiple profiles are on different tailnets without an explicit task
    // scope, avoid guessing the wrong tailnet's proxy.
    if map.len() == 1 {
        map.values().next().cloned()
    } else {
        map.get("").cloned()
    }
}

fn is_tailnet_host(host: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if host.to_ascii_lowercase().ends_with(".ts.net") {
        return true;
    }
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => {
            let [a, b, ..] = ip.octets();
            a == 100 && (64..128).contains(&b)
        }
        Ok(IpAddr::V6(ip)) => {
            let [a, b, c, ..] = ip.segments();
            (a, b, c) == (0xfd7a, 0x115c, 0xa1e0)
        }
        Err(_) => false,
    }
}

async fn connect_via_tailnet_proxy(
    proxy: &TailnetProxyConfig,
    host: &str,
    port: u16,
) -> io::Result<TcpStream> {
    let mut stream = TcpStream::connect(&proxy.addr).await?;
    let _ = stream.set_nodelay(true);
    let authority = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let credentials =
        base64::engine::general_purpose::STANDARD.encode(format!("{}:{}", proxy.user, proxy.pass));
    let req = format!(
        "CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\nProxy-Authorization: Basic {credentials}\r\n\r\n"
    );
    stream.write_all(req.as_bytes()).await?;

    let mut buf = Vec::with_capacity(256);
    let mut byte = [0u8; 1];
    while buf.len() < 4096 {
        let n = stream.read(&mut byte).await?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "tailnet proxy closed during CONNECT",
            ));
        }
        buf.push(byte[0]);
        if buf.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    let header = std::str::from_utf8(&buf).map_err(|_| {
        io::Error::new(io::ErrorKind::InvalidData, "invalid tailnet proxy response")
    })?;
    let status_line = header.lines().next().unwrap_or_default();
    if !status_line.contains(" 200 ") {
        return Err(io::Error::new(
            io::ErrorKind::ConnectionRefused,
            format!("tailnet proxy CONNECT failed: {status_line}"),
        ));
    }
    Ok(stream)
}

async fn connect_ws_inner(
    request: tokio_tungstenite::tungstenite::handshake::client::Request,
    config: Option<WebSocketConfig>,
) -> Result<WsStream, WsError> {
    let uri = request.uri();
    let host = uri
        .host()
        .ok_or(WsError::Url(UrlError::NoHostName))?
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_owned();
    let port = uri.port_u16().unwrap_or(match uri.scheme_str() {
        Some("wss") => 443,
        _ => 80,
    });
    let stream = if is_tailnet_host(&host)
        && let Some(proxy) = tailnet_proxy()
    {
        connect_via_tailnet_proxy(&proxy, &host, port)
            .await
            .map_err(|err| io::Error::new(err.kind(), format!("{host}:{port} via tsnet: {err}")))?
    } else {
        let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
            .await?
            .collect();
        race_connect(interleave_families(addrs))
            .await
            .map_err(|err| io::Error::new(err.kind(), format!("{host}:{port}: {err}")))?
    };
    // Best-effort: a socket that works without NODELAY beats no socket.
    let _ = stream.set_nodelay(true);
    let (stream, progress) = crate::socket::ProgressIo::new(stream);
    let (ws, _response) =
        tokio_tungstenite::client_async_tls_with_config(request, stream, config, None).await?;
    crate::wake::notify_online();
    Ok(crate::socket::Connection {
        socket: ws,
        progress,
    })
}

/// Race TCP connects over an already-ordered address list: one new attempt per
/// [`STAGGER`] tick (immediately on a failure), first success wins, losers are
/// dropped mid-flight.
async fn race_connect(mut queue: VecDeque<SocketAddr>) -> io::Result<TcpStream> {
    let Some(first) = queue.pop_front() else {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "no addresses resolved",
        ));
    };
    let mut pending = FuturesUnordered::new();
    pending.push(TcpStream::connect(first));
    let stagger = tokio::time::sleep(STAGGER);
    tokio::pin!(stagger);

    loop {
        tokio::select! {
            res = pending.next(), if !pending.is_empty() => match res {
                Some(Ok(stream)) => return Ok(stream),
                Some(Err(err)) => {
                    // A failure advances the schedule immediately (§5).
                    match queue.pop_front() {
                        Some(addr) => {
                            pending.push(TcpStream::connect(addr));
                            stagger.as_mut().reset(tokio::time::Instant::now() + STAGGER);
                        }
                        // Last attempt standing: its error is the verdict.
                        None if pending.is_empty() => return Err(err),
                        None => {}
                    }
                }
                None => unreachable!("guarded on !pending.is_empty()"),
            },
            _ = stagger.as_mut(), if !queue.is_empty() => {
                if let Some(addr) = queue.pop_front() {
                    pending.push(TcpStream::connect(addr));
                }
                stagger.as_mut().reset(tokio::time::Instant::now() + STAGGER);
            }
        }
    }
}

/// Alternate address families starting with the resolver's first pick,
/// preserving resolver order within each family (RFC 8305 §4).
fn interleave_families(addrs: Vec<SocketAddr>) -> VecDeque<SocketAddr> {
    let first_is_v6 = addrs.first().is_some_and(SocketAddr::is_ipv6);
    let (preferred, other): (Vec<_>, Vec<_>) =
        addrs.into_iter().partition(|a| a.is_ipv6() == first_is_v6);
    let mut out = VecDeque::with_capacity(preferred.len() + other.len());
    let (mut preferred, mut other) = (preferred.into_iter(), other.into_iter());
    loop {
        match (preferred.next(), other.next()) {
            (None, None) => break,
            (a, b) => {
                out.extend(a);
                out.extend(b);
            }
        }
    }
    out
}
