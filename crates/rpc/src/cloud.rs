//! Explicit Rust RPC over the cloud workspace's opaque multiplexed gateway.
//! Socket lifetimes own RPC subscriptions, never the engine or accepted agent work.
use crate::{RpcClient, RpcError, RpcService, reconnect::Channel};
use futures::{SinkExt, StreamExt, future::BoxFuture, stream::FuturesUnordered};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::Arc, time::Duration};
use tokio::sync::mpsc;
use tokio_tungstenite::{
    connect_async_with_config,
    tungstenite::{Message, client::IntoClientRequest, protocol::WebSocketConfig},
};
use tokio_util::{sync::CancellationToken, task::AbortOnDropHandle};
use zuse_protocol::cloud_gateway::{
    BINARY_TUNNEL_MAGIC, BINARY_TUNNEL_MAX_CHUNK, BinaryTunnelFrame, Direction, Frame, MAX_FRAME,
    Payload, RUST_PROTOCOL, RUST_RPC,
};

/// Carries secrets; intentionally has no Debug implementation.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Grant {
    pub workspace_id: String,
    pub ws_url: String,
    pub protocol: String,
    pub rpc_protocol: String,
    pub credential: String,
    pub generation: i64,
    pub gateway_epoch: i64,
    pub expires_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage_binding: Option<serde_json::Value>,
}
/// How often a gateway socket's owner (the guest, or a desktop channel) checks
/// it. The gateway pings every 15s and drops a peer it has not heard from in
/// 45s; both ends mirror that so neither keeps a half-open socket.
const HEARTBEAT_TICK: Duration = Duration::from_secs(5);
const PING_AFTER: Duration = zuse_protocol::cloud_gateway::PING_EVERY;
const SILENCE_LIMIT: Duration = zuse_protocol::cloud_gateway::SILENCE_LIMIT;
/// Allow slower cellular links time to flush WebSocket control/data writes.
const SOCKET_WRITE_TIMEOUT: Duration = Duration::from_secs(15);
/// A tick arriving this late means the machine itself was paused (or starved):
/// the gateway has certainly closed this socket, so don't wait for silence.
const PAUSE_GAP: Duration = Duration::from_secs(20);

#[derive(Debug, PartialEq, Eq)]
enum Heartbeat {
    Idle,
    Ping,
    Reconnect,
}
/// Pure liveness bookkeeping for the guest's gateway socket.
struct Liveness {
    received: std::time::Instant,
    pinged: std::time::Instant,
    ticked: std::time::Instant,
}
impl Liveness {
    fn new(now: std::time::Instant) -> Self {
        Self {
            received: now,
            pinged: now,
            ticked: now,
        }
    }
    fn received(&mut self, now: std::time::Instant) {
        self.received = now;
    }
    fn tick(&mut self, now: std::time::Instant) -> Heartbeat {
        let gap = now.saturating_duration_since(self.ticked);
        self.ticked = now;
        if gap >= PAUSE_GAP || now.saturating_duration_since(self.received) >= SILENCE_LIMIT {
            return Heartbeat::Reconnect;
        }
        if now.saturating_duration_since(self.pinged) >= PING_AFTER {
            self.pinged = now;
            return Heartbeat::Ping;
        }
        Heartbeat::Idle
    }
}
fn rejected() -> RpcError {
    RpcError::Transport("Cloud workspace connection authorization failed".into())
}
fn millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
fn request(
    grant: &Grant,
    workspace: &str,
) -> Result<tokio_tungstenite::tungstenite::http::Request<()>, RpcError> {
    let url: tokio_tungstenite::tungstenite::http::Uri =
        grant.ws_url.parse().map_err(|_| rejected())?;
    let host = url.host().ok_or_else(rejected)?;
    let loopback = host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    if grant.workspace_id != workspace
        || grant.generation < 1
        || grant.gateway_epoch < 1
        || grant.rpc_protocol != RUST_RPC
        || grant.credential.is_empty()
        || grant.credential.len() > 16384
        || grant.expires_at <= millis()
        || grant.protocol != RUST_PROTOCOL
        || !(url.scheme_str() == Some("wss") || (loopback && url.scheme_str() == Some("ws")))
        || url.authority().is_none_or(|a| a.as_str().contains('@'))
        || url.query().is_some()
        || url.path() != format!("/v1/cloud/workspaces/{workspace}/gateway")
    {
        return Err(rejected());
    }
    let compressed_url = format!(
        "{}?{}={}",
        grant.ws_url,
        zuse_protocol::cloud_gateway::COMPRESSION_QUERY,
        zuse_protocol::cloud_gateway::DEFLATE_STREAM_V1
    );
    let mut request = compressed_url
        .as_str()
        .into_client_request()
        .map_err(|_| rejected())?;
    request.headers_mut().insert(
        "sec-websocket-protocol",
        format!("{}, {}", grant.protocol, grant.credential)
            .parse()
            .map_err(|_| rejected())?,
    );
    if let Some(binding) = &grant.storage_binding {
        let encoded = binding.to_string();
        if encoded.len() > 4096 {
            return Err(rejected());
        }
        request.headers_mut().insert(
            zuse_protocol::cloud::STARTUP_BIND_HEADER,
            encoded.parse().map_err(|_| rejected())?,
        );
    }
    Ok(request)
}
fn handshake_error(error: &tokio_tungstenite::tungstenite::Error) -> RpcError {
    if let tokio_tungstenite::tungstenite::Error::Http(response) = error {
        let status = response.status();
        if status.is_server_error() || status.as_u16() == 429 || status.as_u16() == 409 {
            return RpcError::Transport("Cloud gateway is temporarily unavailable".into());
        }
    }
    rejected()
}
async fn dial(
    grant: &Grant,
    workspace: &str,
) -> Result<
    (
        tokio_tungstenite::WebSocketStream<
            tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
        >,
        bool,
    ),
    RpcError,
> {
    let request = request(grant, workspace)?;
    let config = WebSocketConfig {
        max_message_size: Some(MAX_FRAME),
        max_frame_size: Some(MAX_FRAME),
        ..Default::default()
    };
    let (socket, response) = tokio::time::timeout(
        Duration::from_secs(10),
        connect_async_with_config(request, Some(config), false),
    )
    .await
    .map_err(|_| RpcError::Transport("Cloud gateway connection timed out".into()))?
    .map_err(|error| handshake_error(&error))?;
    if response
        .headers()
        .get("sec-websocket-protocol")
        .and_then(|v| v.to_str().ok())
        != Some(grant.protocol.as_str())
    {
        return Err(rejected());
    }
    let compressed = response
        .headers()
        .get(zuse_protocol::cloud_gateway::COMPRESSION_HEADER)
        .and_then(|v| v.to_str().ok())
        == Some(zuse_protocol::cloud_gateway::DEFLATE_STREAM_V1);
    Ok((socket, compressed))
}
/// The gateway answered but the computer's runtime did not join in time:
/// the computer is down, not the connection to Zuse cloud.
pub const RUNTIME_UNAVAILABLE: &str = "Cloud runtime did not become available";
/// Raw binary side-channel multiplexed over the cloud gateway WebSocket
/// (e.g. direct Poof video/input streams without SSH or Base64/JSON).
pub struct BinaryLink {
    pub incoming: mpsc::Receiver<Vec<u8>>,
    pub outgoing: mpsc::Sender<Vec<u8>>,
}

/// Opens one verified channel. A new grant/connection is required after failure;
/// canonical RPC frames are never automatically resent on another socket.
pub async fn connect_channel(
    grant: Grant,
    workspace: &str,
    cancel: CancellationToken,
) -> Result<Channel, RpcError> {
    let (channel, _) = connect_channel_inner(grant, workspace, cancel, false).await?;
    Ok(channel)
}

/// Same as [`connect_channel`], plus a raw binary side-channel sharing the same
/// gateway socket.
pub async fn connect_channel_with_binary(
    grant: Grant,
    workspace: &str,
    cancel: CancellationToken,
) -> Result<(Channel, BinaryLink), RpcError> {
    let (channel, binary) = connect_channel_inner(grant, workspace, cancel, true).await?;
    Ok((channel, binary.expect("binary channel requested")))
}

async fn connect_channel_inner(
    grant: Grant,
    workspace: &str,
    cancel: CancellationToken,
    with_binary: bool,
) -> Result<(Channel, Option<BinaryLink>), RpcError> {
    let (mut socket, compressed) = tokio::select! {biased; _=cancel.cancelled()=>return Err(RpcError::Closed),socket=dial(&grant,workspace)=>socket?};
    let mut decoder =
        compressed.then(|| crate::deflate_stream::DeflateStreamDecoder::new(MAX_FRAME + 1));
    let ready = async {
        loop {
            match socket.next().await {
                Some(Ok(Message::Text(text))) => {
                    let value: serde_json::Value =
                        serde_json::from_str(&text).map_err(|_| rejected())?;
                    if value["_zuseGateway"] != "availability" {
                        return Err(rejected());
                    }
                    match value["state"].as_str() {
                        Some("available") if value["reset"] != true => return Ok(()),
                        Some("pending") => {}
                        _ => return Err(RpcError::Closed),
                    }
                }
                Some(Ok(Message::Binary(bytes))) if compressed && bytes.starts_with(b"ZD") => {
                    let dec = decoder.as_mut().expect("checked compressed");
                    let Payload::Text(text) =
                        decode_gateway_binary(dec, &bytes).map_err(|_| rejected())?
                    else {
                        return Err(rejected());
                    };
                    let value: serde_json::Value =
                        serde_json::from_str(&text).map_err(|_| rejected())?;
                    if value["_zuseGateway"] != "availability" {
                        return Err(rejected());
                    }
                    match value["state"].as_str() {
                        Some("available") if value["reset"] != true => return Ok(()),
                        Some("pending") => {}
                        _ => return Err(RpcError::Closed),
                    }
                }
                Some(Ok(Message::Ping(bytes))) => socket
                    .send(Message::Pong(bytes))
                    .await
                    .map_err(|_| RpcError::Closed)?,
                _ => return Err(RpcError::Closed),
            }
        }
    };
    tokio::select! {biased; _=cancel.cancelled()=>return Err(RpcError::Closed),ready=tokio::time::timeout(Duration::from_secs(35),ready)=>ready.map_err(|_|RpcError::Transport(RUNTIME_UNAVAILABLE.into()))??}
    let (outgoing, out) = mpsc::channel::<String>(8);
    let (input, incoming) = mpsc::channel::<String>(8);
    let (binary_in_tx, binary_out_rx, binary_link) = if with_binary {
        let (in_tx, in_rx) = mpsc::channel::<Vec<u8>>(256);
        let (out_tx, out_rx) = mpsc::channel::<Vec<u8>>(256);
        (
            Some(in_tx),
            Some(out_rx),
            Some(BinaryLink {
                incoming: in_rx,
                outgoing: out_tx,
            }),
        )
    } else {
        (None, None, None)
    };
    let closed = cancel.child_token();
    tokio::spawn(pump(
        socket,
        input,
        out,
        binary_in_tx,
        binary_out_rx,
        closed.clone(),
        compressed,
        decoder,
        workspace.to_owned(),
    ));
    Ok((
        Channel {
            outgoing,
            incoming,
            closed,
            engine_info: None,
        },
        binary_link,
    ))
}
const MIN_GATEWAY_COMPRESS_BYTES: usize = 256;
const GATEWAY_KIND_TEXT: u8 = 0;
const GATEWAY_KIND_BINARY: u8 = 1;

fn encode_gateway_frame(
    encoder: &mut Option<crate::deflate_stream::DeflateStreamEncoder>,
    kind: u8,
    payload: &[u8],
) -> Result<Option<Message>, ()> {
    let Some(enc) = encoder.as_mut() else {
        return Ok(None);
    };
    if payload.len() < MIN_GATEWAY_COMPRESS_BYTES {
        return Ok(None);
    }
    let mut framed = Vec::with_capacity(1 + payload.len());
    framed.push(kind);
    framed.extend_from_slice(payload);
    let compressed = enc.encode(&framed)?;
    Ok(Some(Message::Binary(compressed)))
}

fn decode_gateway_binary(
    decoder: &mut crate::deflate_stream::DeflateStreamDecoder,
    bytes: &[u8],
) -> Result<Payload, ()> {
    let raw = decoder.decode(bytes)?;
    match raw.split_first() {
        Some((&GATEWAY_KIND_TEXT, rest)) => {
            let text = std::str::from_utf8(rest).map_err(|_| ())?;
            Ok(Payload::Text(text.to_owned()))
        }
        Some((&GATEWAY_KIND_BINARY, rest)) => Ok(Payload::Binary(rest.to_vec())),
        _ => Err(()),
    }
}

/// How long one incoming frame may wait for the RPC client to take it. While
/// it waits the socket is not read, so the gateway slows the runtime down
/// (flow control) instead of this side dropping the channel; outgoing frames
/// keep flowing meanwhile. Below `PAUSE_GAP`, so a wait never reads as a
/// paused machine.
const INPUT_STALL_LIMIT: Duration = Duration::from_secs(10);
/// Close code the gateway sends when the computer paused or slept.
const GATEWAY_CLOSE_PAUSED: u16 = 4103;
/// Longest close reason kept in logs (gateway reasons are short fixed text).
const CLOSE_REASON_LOG_BYTES: usize = 64;

/// Why a desktop channel ended, logged once with a stable code. Never holds
/// grant material: close reasons are the peer's fixed text, truncated.
#[derive(Debug, PartialEq, Eq)]
enum PumpEnd {
    Stopped,
    Silent,
    Availability,
    Closed {
        code: Option<u16>,
        reason: String,
    },
    ReadEnded,
    /// What was wrong with the frame (a fixed label) and its size on the wire
    /// and as declared in the compression header. Never the frame's content.
    InvalidFrame {
        detail: &'static str,
        bytes: usize,
        declared: Option<u32>,
    },
    ClientStalled,
    ClientGone,
    OutgoingEnded,
    OutgoingTooLarge,
    WriteFailed,
}
impl PumpEnd {
    fn code(&self) -> &'static str {
        match self {
            Self::Stopped => "stopped",
            Self::Silent => "heartbeat_silence",
            Self::Availability => "availability_changed",
            // The gateway's "workspace paused": the computer slept. The
            // channel reconnects as for any close; only the log differs.
            Self::Closed {
                code: Some(GATEWAY_CLOSE_PAUSED),
                ..
            } => "workspace_paused",
            Self::Closed { .. } => "closed_by_gateway",
            Self::ReadEnded => "read_error_or_eof",
            Self::InvalidFrame { .. } => "invalid_frame",
            Self::ClientStalled => "rpc_client_stalled",
            Self::ClientGone => "rpc_client_gone",
            Self::OutgoingEnded => "outgoing_ended",
            Self::OutgoingTooLarge => "outgoing_too_large",
            Self::WriteFailed => "write_timeout_or_error",
        }
    }
    fn closed(frame: Option<tokio_tungstenite::tungstenite::protocol::CloseFrame>) -> Self {
        match frame {
            Some(frame) => {
                let mut reason: String = frame.reason.to_string();
                if reason.len() > CLOSE_REASON_LOG_BYTES {
                    let mut cut = CLOSE_REASON_LOG_BYTES;
                    while !reason.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    reason.truncate(cut);
                }
                Self::Closed {
                    code: Some(u16::from(frame.code)),
                    reason,
                }
            }
            None => Self::Closed {
                code: None,
                reason: String::new(),
            },
        }
    }
    fn log(&self, workspace: &str) {
        match self {
            Self::Stopped => {}
            Self::Closed { code, reason } => tracing::info!(
                workspace,
                end = self.code(),
                close_code = ?code,
                close_reason = %reason,
                "Cloud channel ended"
            ),
            Self::InvalidFrame {
                detail,
                bytes,
                declared,
            } => tracing::info!(
                workspace,
                end = self.code(),
                detail,
                bytes,
                declared = ?declared,
                "Cloud channel ended"
            ),
            _ => tracing::info!(workspace, end = self.code(), "Cloud channel ended"),
        }
    }
}

fn is_availability(text: &str) -> bool {
    text.len() <= 512
        && serde_json::from_str::<serde_json::Value>(text)
            .ok()
            .is_some_and(|v| v["_zuseGateway"] == "availability")
}

async fn send_outgoing<S>(
    socket: &mut tokio_tungstenite::WebSocketStream<S>,
    encoder: &mut Option<crate::deflate_stream::DeflateStreamEncoder>,
    next: Option<String>,
) -> Result<(), PumpEnd>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let Some(next) = next else {
        return Err(PumpEnd::OutgoingEnded);
    };
    if next.len() > zuse_protocol::cloud_gateway::MAX_PAYLOAD {
        return Err(PumpEnd::OutgoingTooLarge);
    }
    let encoded = encode_gateway_frame(encoder, GATEWAY_KIND_TEXT, next.as_bytes())
        .map_err(|_| PumpEnd::OutgoingTooLarge)?;
    let msg = encoded.unwrap_or_else(|| Message::Text(next.into()));
    match tokio::time::timeout(SOCKET_WRITE_TIMEOUT, socket.send(msg)).await {
        Ok(Ok(())) => Ok(()),
        _ => Err(PumpEnd::WriteFailed),
    }
}

/// Hands one incoming frame to the RPC client, waiting up to
/// `INPUT_STALL_LIMIT` while it is busy. Outgoing frames are still written
/// meanwhile: the client's reader may itself be waiting to send (a stream
/// cancel), and must not deadlock against this wait.
async fn deliver<S>(
    socket: &mut tokio_tungstenite::WebSocketStream<S>,
    encoder: &mut Option<crate::deflate_stream::DeflateStreamEncoder>,
    input: &mpsc::Sender<String>,
    out: &mut mpsc::Receiver<String>,
    stop: &CancellationToken,
    text: String,
) -> Result<(), PumpEnd>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let send = input.send(text);
    tokio::pin!(send);
    let stall = tokio::time::sleep(INPUT_STALL_LIMIT);
    tokio::pin!(stall);
    loop {
        tokio::select! {biased;
            _ = stop.cancelled() => return Err(PumpEnd::Stopped),
            sent = &mut send => return sent.map_err(|_| PumpEnd::ClientGone),
            _ = &mut stall => return Err(PumpEnd::ClientStalled),
            next = out.recv() => send_outgoing(socket, encoder, next).await?,
        }
    }
}

/// Hands one incoming binary tunnel frame to the binary consumer without
/// silently dropping bytes. If the consumer stays stalled past
/// `INPUT_STALL_LIMIT`, ends the channel cleanly so the transport reconnects
/// instead of continuing with a hole in the byte stream.
async fn deliver_binary<S>(
    socket: &mut tokio_tungstenite::WebSocketStream<S>,
    encoder: &mut Option<crate::deflate_stream::DeflateStreamEncoder>,
    binary_in: &Option<mpsc::Sender<Vec<u8>>>,
    out: &mut mpsc::Receiver<String>,
    stop: &CancellationToken,
    bytes: Vec<u8>,
) -> Result<(), PumpEnd>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let Some(tx) = binary_in else {
        return Ok(());
    };
    let send = tx.send(bytes);
    tokio::pin!(send);
    let stall = tokio::time::sleep(INPUT_STALL_LIMIT);
    tokio::pin!(stall);
    loop {
        tokio::select! {biased;
            _ = stop.cancelled() => return Err(PumpEnd::Stopped),
            sent = &mut send => return sent.map_err(|_| PumpEnd::ClientGone),
            _ = &mut stall => return Err(PumpEnd::ClientStalled),
            next = out.recv() => send_outgoing(socket, encoder, next).await?,
        }
    }
}

/// Carries one desktop channel until either side ends it. The gateway pings
/// every 15s, so a socket that stays silent for 45s (a sleeping laptop, a
/// network change, a dropped NAT entry) is half-open: close it so the
/// controller reconnects and every watch resubscribes, instead of leaving the
/// chat on a transcript that silently stopped updating. The same bookkeeping
/// keeps the runtime's side of the gateway honest. Why it ended is logged
/// once ([`PumpEnd`]), including the gateway's close code.
async fn pump<S>(
    socket: tokio_tungstenite::WebSocketStream<S>,
    input: mpsc::Sender<String>,
    out: mpsc::Receiver<String>,
    binary_in: Option<mpsc::Sender<Vec<u8>>>,
    binary_out: Option<mpsc::Receiver<Vec<u8>>>,
    stop: CancellationToken,
    compressed: bool,
    decoder: Option<crate::deflate_stream::DeflateStreamDecoder>,
    workspace: String,
) where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let _closed = stop.clone().drop_guard();
    let end = pump_until_end(
        socket, input, out, binary_in, binary_out, stop, compressed, decoder,
    )
    .await;
    end.log(&workspace);
}

async fn recv_opt(rx: &mut Option<mpsc::Receiver<Vec<u8>>>) -> Option<Vec<u8>> {
    match rx {
        Some(rx) => rx.recv().await,
        None => std::future::pending().await,
    }
}

async fn pump_until_end<S>(
    mut socket: tokio_tungstenite::WebSocketStream<S>,
    input: mpsc::Sender<String>,
    mut out: mpsc::Receiver<String>,
    binary_in: Option<mpsc::Sender<Vec<u8>>>,
    mut binary_out: Option<mpsc::Receiver<Vec<u8>>>,
    stop: CancellationToken,
    compressed: bool,
    mut decoder: Option<crate::deflate_stream::DeflateStreamDecoder>,
) -> PumpEnd
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    // Tokio's clock is the same monotonic clock in production; tests pause it.
    let now = || tokio::time::Instant::now().into_std();
    let mut liveness = Liveness::new(now());
    let mut heartbeat = tokio::time::interval(HEARTBEAT_TICK);
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    heartbeat.tick().await;
    let mut encoder = compressed.then(crate::deflate_stream::DeflateStreamEncoder::new);
    let end = loop {
        let step: Result<(), PumpEnd> = tokio::select! {biased;
            _=stop.cancelled()=>Err(PumpEnd::Stopped),
            _=heartbeat.tick()=>match liveness.tick(now()) {
                Heartbeat::Idle=>Ok(()),
                Heartbeat::Ping=>match tokio::time::timeout(SOCKET_WRITE_TIMEOUT,socket.send(Message::Ping(Vec::new().into()))).await {
                    Ok(Ok(()))=>Ok(()),
                    _=>Err(PumpEnd::WriteFailed),
                },
                Heartbeat::Reconnect=>Err(PumpEnd::Silent),
            },
            next=socket.next()=> {liveness.received(now());match next {
                Some(Ok(Message::Text(text)))=> {
                    if is_availability(&text) {
                        Err(PumpEnd::Availability)
                    } else {
                        deliver(&mut socket,&mut encoder,&input,&mut out,&stop,text.to_string()).await
                    }
                }
                Some(Ok(Message::Binary(bytes))) if compressed && bytes.starts_with(b"ZD") => {
                    let dec = decoder.as_mut().expect("checked compressed");
                    match decode_gateway_binary(dec, &bytes) {
                        Ok(Payload::Text(text)) if is_availability(&text) => Err(PumpEnd::Availability),
                        Ok(Payload::Text(text)) => deliver(&mut socket,&mut encoder,&input,&mut out,&stop,text).await,
                        Ok(Payload::Binary(raw)) if raw.starts_with(BINARY_TUNNEL_MAGIC) => {
                            deliver_binary(&mut socket, &mut encoder, &binary_in, &mut out, &stop, raw).await
                        }
                        decoded => Err(PumpEnd::InvalidFrame {
                            detail: if decoded.is_ok() { "binary_payload" } else { "decode_failed" },
                            bytes: bytes.len(),
                            declared: bytes.get(2..6).map(|n| u32::from_le_bytes([n[0], n[1], n[2], n[3]])),
                        }),
                    }
                }
                Some(Ok(Message::Binary(bytes))) if bytes.starts_with(BINARY_TUNNEL_MAGIC) => {
                    deliver_binary(&mut socket, &mut encoder, &binary_in, &mut out, &stop, bytes).await
                }
                Some(Ok(Message::Ping(bytes)))=>match tokio::time::timeout(SOCKET_WRITE_TIMEOUT,socket.send(Message::Pong(bytes))).await {
                    Ok(Ok(()))=>Ok(()),
                    _=>Err(PumpEnd::WriteFailed),
                },
                Some(Ok(Message::Pong(_)))=>Ok(()),
                Some(Ok(Message::Close(frame)))=>Err(PumpEnd::closed(frame)),
                Some(Ok(Message::Binary(bytes)))=>Err(PumpEnd::InvalidFrame {
                    detail: if compressed { "binary_without_compression_header" } else { "binary_on_text_channel" },
                    bytes: bytes.len(),
                    declared: None,
                }),
                Some(Ok(_))=>Err(PumpEnd::InvalidFrame { detail: "raw_frame", bytes: 0, declared: None }),
                Some(Err(_))|None=>Err(PumpEnd::ReadEnded),
            }},
            next=out.recv()=>send_outgoing(&mut socket,&mut encoder,next).await,
            Some(bytes)=recv_opt(&mut binary_out)=> {
                if bytes.len() > MAX_FRAME {
                    Err(PumpEnd::OutgoingTooLarge)
                } else {
                    match tokio::time::timeout(SOCKET_WRITE_TIMEOUT, socket.send(Message::Binary(bytes))).await {
                        Ok(Ok(())) => Ok(()),
                        _ => Err(PumpEnd::WriteFailed),
                    }
                }
            },
        };
        if let Err(end) = step {
            break end;
        }
    };
    let _ = tokio::time::timeout(Duration::from_secs(1), socket.close(None)).await;
    end
}
pub struct Connection {
    pub client: RpcClient,
    pub closed: CancellationToken,
}
pub async fn connect(
    grant: Grant,
    workspace: &str,
    cancel: CancellationToken,
) -> Result<Connection, RpcError> {
    let channel = connect_channel(grant, workspace, cancel).await?;
    Ok(Connection {
        client: RpcClient::new(channel.outgoing, channel.incoming),
        closed: channel.closed,
    })
}
struct Peer {
    input: mpsc::Sender<String>,
    binary_streams: HashMap<u32, mpsc::Sender<Vec<u8>>>,
    binary_cancel: CancellationToken,
    _task: AbortOnDropHandle<()>,
}
impl Drop for Peer {
    fn drop(&mut self) {
        self.binary_cancel.cancel();
    }
}
#[derive(Deserialize)]
#[serde(tag = "type")]
enum Control {
    #[serde(rename = "client.open", rename_all = "camelCase")]
    Open {
        connection_id: String,
        actor_id: String,
        permission: String,
    },
    #[serde(rename = "client.close", rename_all = "camelCase")]
    Close { connection_id: String },
    #[serde(rename = "runtime.command")]
    Command,
    /// `zuse_protocol::cloud_runtime_updates::POLL_NOW_METHOD`.
    #[serde(rename = "runtime.update.pollNow")]
    RuntimeUpdatePollNow,
    /// A control a newer gateway added. Ignored: dropping the connection
    /// over it would cut every chat on this computer.
    #[serde(other)]
    Unknown,
}
/// Woken when the gateway asks this runtime to poll for a runtime update now.
/// Like `runtime.command`, the nudge carries no authority: the runtime still
/// fetches and verifies the signed directive itself.
pub fn runtime_update_poll_requests() -> &'static tokio::sync::Notify {
    static REQUESTS: std::sync::OnceLock<tokio::sync::Notify> = std::sync::OnceLock::new();
    REQUESTS.get_or_init(tokio::sync::Notify::new)
}
/// "You have a command" hints from the gateway. A hint carries no command and
/// no authority: the runtime still leases from its durable mailbox, which
/// stays the only source of truth. Hints only decide when to ask.
pub struct CommandPush {
    hints: tokio::sync::Notify,
    active: tokio::sync::watch::Sender<bool>,
}
impl Default for CommandPush {
    fn default() -> Self {
        Self {
            hints: tokio::sync::Notify::new(),
            active: tokio::sync::watch::Sender::new(false),
        }
    }
}
impl CommandPush {
    /// Ask the mailbox to lease now. Hints that arrive while it is busy
    /// coalesce into one pending wake, so none is lost.
    pub fn hint(&self) {
        self.hints.notify_one();
    }
    /// Resolves at the next hint, or at once for a hint already pending.
    pub async fn hinted(&self) {
        self.hints.notified().await
    }
    /// True while the current gateway connection has proven it sends hints.
    /// Older servers never send them, so the runtime keeps long-polling there.
    pub fn active(&self) -> tokio::sync::watch::Receiver<bool> {
        self.active.subscribe()
    }
    /// The gateway sent a hint on this connection, so it pushes commands.
    pub fn received(&self) {
        self.active.send_replace(true);
        self.hint();
    }
    /// A gateway connection opened. Commands may have arrived while it was
    /// down, so lease now. Push is not trusted until the gateway sends a hint.
    pub fn connected(&self) {
        self.active.send_replace(false);
        self.hint();
    }
    /// The gateway connection ended: fall back to long-polling.
    pub fn disconnected(&self) {
        self.active.send_replace(false);
    }
}
/// The process-wide hints fed by this runtime's gateway attachment.
pub fn command_push() -> &'static Arc<CommandPush> {
    static PUSH: std::sync::OnceLock<Arc<CommandPush>> = std::sync::OnceLock::new();
    PUSH.get_or_init(Default::default)
}
/// Ends push mode however the gateway attachment returns.
struct PushConnection<'a>(&'a CommandPush);
impl Drop for PushConnection<'_> {
    fn drop(&mut self) {
        self.0.disconnected();
    }
}
/// Runs the already assembled engine on one authenticated gateway attachment.
/// Returning tears down transport subscriptions; the caller retains engine ownership.
pub async fn serve_guest(
    service: Arc<dyn RpcService>,
    grant: Grant,
    workspace: &str,
    owner: &str,
    cancel: CancellationToken,
) -> Result<(), RpcError> {
    serve_guest_connected(service, grant, workspace, owner, cancel, None).await
}

/// Why a direct connection to this computer's engine was refused. The client
/// gets it as the error of every request it sends, so it fails at once
/// instead of waiting out its own timeout.
pub const DIRECT_ACCESS_REFUSED: &str = "cloud_direct_access_refused";

/// Who may open a direct connection to the engine of the computer owned by
/// `owner`. The gateway only forwards a `client.open` for a grant the server
/// signed after checking the actor's current access to this computer, and it
/// revalidates every edit peer while it stays connected (close 4102 when the
/// access ends). The runtime checks what that grant says:
///
/// - Only `edit` serves a peer. The engine has no read-only mode, so a viewer
///   reads the chat through the server instead.
/// - A personal computer serves only its owner.
/// - A team computer serves any member the server granted edit. It cannot
///   compare the actor with its owner (the organization), so it requires a
///   well-formed member id and never the organization itself. Work a member
///   starts still goes through server admission, which records the member
///   and checks their access per command (see the supervisor).
///
/// Before 2026-12-21 a team computer ignored every `client.open`, so the
/// desktop's identity check on the remote engine never got an answer and a
/// team cloud Intern could not take an answer or a message.
pub fn admits_direct_client(owner: &str, actor: &str, permission: &str) -> bool {
    if permission != "edit" || owner.is_empty() {
        return false;
    }
    match owner.strip_prefix("organization:") {
        Some(organization) => {
            !organization.is_empty()
                && !actor.is_empty()
                && actor.len() <= 512
                && !actor.starts_with("organization:")
                && !actor.chars().any(|c| c.is_control() || c.is_whitespace())
        }
        None => actor == owner,
    }
}

/// The error reply to a request on a refused connection, or `None` for a
/// frame that expects no reply (a cancel, or one that is not a request).
fn refusal_reply(text: &str) -> Option<String> {
    let frame: crate::ClientFrame = serde_json::from_str(text).ok()?;
    if frame.cancel || frame.method.is_none() {
        return None;
    }
    serde_json::to_string(&crate::ServerFrame {
        id: frame.id,
        err: Some(DIRECT_ACCESS_REFUSED.into()),
        ..Default::default()
    })
    .ok()
}

/// Signals only after the authenticated WebSocket upgrade has succeeded.
pub async fn serve_guest_connected(
    service: Arc<dyn RpcService>,
    grant: Grant,
    workspace: &str,
    owner: &str,
    cancel: CancellationToken,
    connected: Option<tokio::sync::oneshot::Sender<()>>,
) -> Result<(), RpcError> {
    // Besides client RPC, this authenticated connection carries startup
    // acknowledgement, mailbox hints and the inference relay.
    let (mut socket, compressed) = tokio::select! {biased; _=cancel.cancelled()=>return Ok(()),socket=dial(&grant,workspace)=>socket?};
    let (_inference_connection, mut inference_requests) =
        crate::cloud_inference::connect(workspace);
    if let Some(connected) = connected {
        let _ = connected.send(());
    }
    let push = command_push();
    push.connected();
    let _push_connection = PushConnection(push);
    let mut peers = HashMap::<String, Peer>::new();
    // Connections refused by `admits_direct_client`: each request on one is
    // answered with `DIRECT_ACCESS_REFUSED`, and the socket stays up.
    let mut refused = std::collections::HashSet::<String>::new();
    let (output, mut outgoing) = mpsc::channel::<(String, String)>(16);
    let (binary_output, mut binary_outgoing) = mpsc::channel::<(String, Vec<u8>)>(256);
    let mut liveness = Liveness::new(std::time::Instant::now());
    let mut heartbeat = tokio::time::interval(HEARTBEAT_TICK);
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    heartbeat.tick().await;
    let mut encoder = compressed.then(crate::deflate_stream::DeflateStreamEncoder::new);
    let mut decoder =
        compressed.then(|| crate::deflate_stream::DeflateStreamDecoder::new(MAX_FRAME + 1));

    let inference_pending = Arc::new(std::sync::Mutex::new(HashMap::<
        String,
        mpsc::Sender<zuse_protocol::cloud_gateway::InferenceReply>,
    >::new()));
    let inference_replies = inference_pending.clone();
    // One per request sent, until its reader is through with it.
    let mut inference_readers = FuturesUnordered::<BoxFuture<'static, (String, bool)>>::new();
    let handle_control = |text: &str,
                          peers: &mut HashMap<String, Peer>,
                          refused: &mut std::collections::HashSet<String>|
     -> Result<(), RpcError> {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(text) {
            if value["type"] == zuse_protocol::cloud_gateway::INFERENCE_REPLY {
                if let Ok(reply) = serde_json::from_value::<
                    zuse_protocol::cloud_gateway::InferenceReply,
                >(value["reply"].clone())
                {
                    let mut pending = inference_replies.lock().unwrap();
                    if let Some(sender) = pending.get(&reply.id).cloned() {
                        let id = reply.id.clone();
                        let done = reply.done;
                        let failed = sender.try_send(reply).is_err();
                        if done || failed {
                            pending.remove(&id);
                        }
                    }
                }
                return Ok(());
            }
        }
        let message: Control = serde_json::from_str(text)
            .map_err(|_| RpcError::Transport("Invalid cloud gateway control message".into()))?;
        match message {
            Control::Open {
                connection_id,
                actor_id,
                permission,
            } => {
                if connection_id.is_empty()
                    || connection_id.len() > 512
                    || peers.len() + refused.len() >= 64
                {
                    return Err(rejected());
                }
                if !admits_direct_client(owner, &actor_id, &permission) {
                    // A refusal concerns this one client. Failing the whole
                    // socket would cut every other chat on this computer.
                    tracing::info!(
                        workspace,
                        connection = %connection_id,
                        permission = %permission,
                        reason = DIRECT_ACCESS_REFUSED,
                        "Direct client refused"
                    );
                    peers.remove(&connection_id);
                    refused.insert(connection_id);
                    return Ok(());
                }
                refused.remove(&connection_id);
                let (input, receiver) = mpsc::channel(8);
                let (sender, mut replies) = mpsc::channel(8);
                let service = service.clone();
                let output = output.clone();
                let id = connection_id.clone();
                let task = tokio::spawn(async move {
                    tokio::select! {
                        _=crate::serve_connection(service,sender,receiver)=>{},
                        _=async {
                            while let Some(reply)=replies.recv().await {
                                if output.send((id.clone(),reply)).await.is_err() {break;}
                            }
                        }=>{},
                    }
                });
                peers.insert(
                    connection_id,
                    Peer {
                        input,
                        binary_streams: HashMap::new(),
                        binary_cancel: CancellationToken::new(),
                        _task: AbortOnDropHandle::new(task),
                    },
                );
            }
            Control::Close { connection_id } => {
                peers.remove(&connection_id);
                refused.remove(&connection_id);
            }
            Control::Command => push.received(),
            Control::RuntimeUpdatePollNow => runtime_update_poll_requests().notify_one(),
            Control::Unknown => {}
        }
        Ok(())
    };

    loop {
        tokio::select! {biased;
            _=cancel.cancelled()=>break,
            _=heartbeat.tick()=>match liveness.tick(std::time::Instant::now()) {
                Heartbeat::Idle=>{},
                Heartbeat::Ping=>{tokio::time::timeout(SOCKET_WRITE_TIMEOUT,socket.send(Message::Ping(Vec::new().into()))).await.map_err(|_|RpcError::Closed)?.map_err(|_|RpcError::Closed)?;}
                // A machine woken from a pause, or a peer that stopped answering,
                // holds a socket the gateway has already dropped. Reconnect now.
                Heartbeat::Reconnect=>return Err(RpcError::Closed),
            },
            Some((id,whole))=inference_readers.next(), if !inference_readers.is_empty()=> {
                if !whole {
                    inference_pending.lock().unwrap().remove(&id);
                    let text = serde_json::json!({"type":zuse_protocol::cloud_gateway::INFERENCE_CANCEL,"id":id}).to_string();
                    tokio::time::timeout(SOCKET_WRITE_TIMEOUT,socket.send(Message::Text(text.into()))).await.map_err(|_|RpcError::Closed)?.map_err(|_|RpcError::Closed)?;
                }
            }
            incoming=socket.next()=>{liveness.received(std::time::Instant::now());match incoming {
                Some(Ok(Message::Text(text)))=> {
                    handle_control(&text, &mut peers, &mut refused)?;
                }
                Some(Ok(Message::Binary(bytes)))=> {
                    let payload = if let Some(dec) = &mut decoder {
                        if bytes.starts_with(b"ZD") {
                            decode_gateway_binary(dec, &bytes).map_err(|_| rejected())?
                        } else {
                            Payload::Binary(bytes)
                        }
                    } else {
                        Payload::Binary(bytes)
                    };
                    match payload {
                        Payload::Text(text) => handle_control(&text, &mut peers, &mut refused)?,
                        Payload::Binary(bytes) => {
                            let frame=Frame::decode(&bytes).ok_or_else(rejected)?;
                            if frame.direction!=Direction::Client {return Err(rejected());}
                            if refused.contains(&frame.connection_id) {
                                if let Payload::Text(text) = &frame.payload {
                                    if let Some(reply) = refusal_reply(text) {
                                        // Best effort: a full queue drops the
                                        // reply, and the client times out.
                                        let _ = output.try_send((frame.connection_id.clone(), reply));
                                    }
                                }
                            } else if let Some(peer)=peers.get_mut(&frame.connection_id) {
                                match frame.payload {
                                    Payload::Text(text) => {
                                        if !matches!(tokio::time::timeout(Duration::from_secs(2),peer.input.send(text)).await,Ok(Ok(()))) {return Err(RpcError::Transport("Cloud client exceeded runtime capacity".into()));}
                                    }
                                    Payload::Binary(bin) if bin.starts_with(BINARY_TUNNEL_MAGIC) => {
                                        if let Some(tunnel_frame) = BinaryTunnelFrame::decode(&bin) {
                                            handle_runtime_binary_tunnel(
                                                &frame.connection_id,
                                                peer,
                                                tunnel_frame,
                                                &binary_output,
                                            );
                                        }
                                    }
                                    Payload::Binary(_) => {
                                        return Err(RpcError::BadParams("Rust cloud RPC requires text frames".into()));
                                    }
                                }
                            }
                        }
                    }
                }
                Some(Ok(Message::Ping(bytes)))=> {tokio::time::timeout(SOCKET_WRITE_TIMEOUT,socket.send(Message::Pong(bytes))).await.map_err(|_|RpcError::Closed)?.map_err(|_|RpcError::Closed)?;}
                Some(Ok(Message::Pong(_)))=>{},
                Some(Ok(Message::Close(Some(frame)))) if u16::from(frame.code)==4101=>return Err(RpcError::Capability("cloud.runtime_fenced".into())),
                _=>return Err(RpcError::Closed),
            }},
            pending=inference_requests.recv()=> {
                let Some(pending) = pending else {return Err(RpcError::Closed);};
                inference_pending.lock().unwrap().retain(|_, sender| !sender.is_closed());
                if inference_pending.lock().unwrap().len() >= 4 {continue;}
                let id = pending.request.id.clone();
                let text = serde_json::json!({"type":zuse_protocol::cloud_gateway::INFERENCE_REQUEST,"request":pending.request}).to_string();
                if text.len() > zuse_protocol::cloud_gateway::MAX_PAYLOAD {
                    let _ = pending.replies.try_send(zuse_protocol::cloud_gateway::InferenceReply {id, status:Some(413), data:vec![], done:true});
                    continue;
                }
                inference_pending.lock().unwrap().insert(id.clone(), pending.replies);
                let reader = pending.reader;
                inference_readers.push(Box::pin(async move {(id, reader.await.is_ok())}));
                tokio::time::timeout(SOCKET_WRITE_TIMEOUT,socket.send(Message::Text(text.into()))).await.map_err(|_|RpcError::Closed)?.map_err(|_|RpcError::Closed)?;
            }
            reply=outgoing.recv()=> {
                let Some((id,payload))=reply else {return Err(RpcError::Closed);};
                if !peers.contains_key(&id) && !refused.contains(&id) {continue;}
                let frame=Frame {direction:Direction::Runtime,connection_id:id,payload:Payload::Text(payload)}.encode().ok_or_else(rejected)?;
                let encoded = encode_gateway_frame(&mut encoder, GATEWAY_KIND_BINARY, &frame).map_err(|_| rejected())?;
                let msg = encoded.unwrap_or_else(|| Message::Binary(frame));
                tokio::time::timeout(SOCKET_WRITE_TIMEOUT,socket.send(msg)).await.map_err(|_|RpcError::Closed)?.map_err(|_|RpcError::Closed)?;
            }
            bin=binary_outgoing.recv()=> {
                let Some((id,payload))=bin else {return Err(RpcError::Closed);};
                if !peers.contains_key(&id) {continue;}
                // Send raw binary tunnel frames uncompressed (gateway passes non-ZD frames through).
                let frame=Frame {direction:Direction::Runtime,connection_id:id,payload:Payload::Binary(payload)}.encode().ok_or_else(rejected)?;
                tokio::time::timeout(SOCKET_WRITE_TIMEOUT,socket.send(Message::Binary(frame))).await.map_err(|_|RpcError::Closed)?.map_err(|_|RpcError::Closed)?;
            }
        }
    }
    peers.clear();
    let _ = tokio::time::timeout(Duration::from_secs(1), socket.close(None)).await;
    Ok(())
}

/// Handle a client's binary loopback tunnel frame (`ZP`) inside the guest runtime.
fn handle_runtime_binary_tunnel(
    connection_id: &str,
    peer: &mut Peer,
    frame: BinaryTunnelFrame,
    output: &mpsc::Sender<(String, Vec<u8>)>,
) {
    const MAX_STREAMS_PER_PEER: usize = 32;
    match frame {
        BinaryTunnelFrame::Open { stream_id, target } => {
            peer.binary_streams.retain(|_, tx| !tx.is_closed());
            if peer.binary_streams.len() >= MAX_STREAMS_PER_PEER
                || peer.binary_streams.contains_key(&stream_id)
            {
                if let Some(close) = (BinaryTunnelFrame::Close { stream_id }).encode() {
                    let _ = output.try_send((connection_id.to_owned(), close));
                }
                return;
            }
            let (tx, mut rx) = mpsc::channel::<Vec<u8>>(128);
            peer.binary_streams.insert(stream_id, tx);
            let out = output.clone();
            let conn = connection_id.to_owned();
            let cancel = peer.binary_cancel.clone();
            let port = target.loopback_port();
            tokio::spawn(async move {
                use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
                let stream = tokio::select! {
                    _ = cancel.cancelled() => return,
                    res = tokio::net::TcpStream::connect(("127.0.0.1", port)) => res,
                };
                let Ok(stream) = stream else {
                    if let Some(close) = (BinaryTunnelFrame::Close { stream_id }).encode() {
                        let _ = out.send((conn, close)).await;
                    }
                    return;
                };
                let _ = stream.set_nodelay(true);
                let (mut read, mut write) = stream.into_split();
                let write_task = tokio::spawn(async move {
                    while let Some(chunk) = rx.recv().await {
                        if write.write_all(&chunk).await.is_err() {
                            break;
                        }
                    }
                    let _ = write.shutdown().await;
                });
                let mut buf = vec![0u8; BINARY_TUNNEL_MAX_CHUNK];
                loop {
                    let n = tokio::select! {
                        _ = cancel.cancelled() => break,
                        res = read.read(&mut buf) => match res {
                            Ok(0) | Err(_) => break,
                            Ok(n) => n,
                        },
                    };
                    if let Some(wire) = (BinaryTunnelFrame::Data {
                        stream_id,
                        payload: buf[..n].to_vec(),
                    })
                    .encode()
                    {
                        if out.send((conn.clone(), wire)).await.is_err() {
                            break;
                        }
                    }
                }
                write_task.abort();
                if let Some(close) = (BinaryTunnelFrame::Close { stream_id }).encode() {
                    let _ = out.send((conn, close)).await;
                }
            });
        }
        BinaryTunnelFrame::Data { stream_id, payload } => {
            if let Some(tx) = peer.binary_streams.get(&stream_id) {
                if tx.try_send(payload).is_err() {
                    peer.binary_streams.remove(&stream_id);
                    if let Some(close) = (BinaryTunnelFrame::Close { stream_id }).encode() {
                        let _ = output.try_send((connection_id.to_owned(), close));
                    }
                }
            }
        }
        BinaryTunnelFrame::Close { stream_id } => {
            peer.binary_streams.remove(&stream_id);
        }
    }
}

#[cfg(test)]
mod control_tests {
    use super::*;
    struct NoDirectRpc;

    #[async_trait::async_trait]
    impl RpcService for NoDirectRpc {
        async fn handle(&self, _: &str, _: serde_json::Value) -> Result<crate::RpcReply, RpcError> {
            panic!("organization runtime accepted a direct RPC")
        }
    }

    #[tokio::test]
    async fn organization_guest_refuses_a_viewer_without_dropping_the_computer() {
        use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let workspace = "workspace-test";
        let grant = Grant {
            workspace_id: workspace.into(),
            ws_url: format!(
                "ws://{}/v1/cloud/workspaces/{workspace}/gateway",
                listener.local_addr().unwrap()
            ),
            protocol: RUST_PROTOCOL.into(),
            rpc_protocol: RUST_RPC.into(),
            credential: "local-test".into(),
            generation: 1,
            gateway_epoch: 1,
            expires_at: millis() + 10_000,
            storage_binding: None,
        };
        let cancel = CancellationToken::new();
        let (connected, connection) = tokio::sync::oneshot::channel();
        let guest = tokio::spawn(serve_guest_connected(
            Arc::new(NoDirectRpc),
            grant,
            workspace,
            "organization:team",
            cancel.clone(),
            Some(connected),
        ));
        tokio::time::timeout(Duration::from_secs(3), async {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_hdr_async(stream, |_: &Request, mut response: Response| {
                response.headers_mut().insert("sec-websocket-protocol", RUST_PROTOCOL.parse().unwrap());
                Ok(response)
            }).await.unwrap();
            connection.await.unwrap();
            // A viewer's grant opens no direct peer: its request is refused
            // at once, and the computer's socket stays up.
            socket.send(Message::Text(r#"{"type":"client.open","connectionId":"test-peer","actorId":"user-member","permission":"view"}"#.into())).await.unwrap();
            let frame = Frame {
                direction: Direction::Client,
                connection_id: "test-peer".into(),
                payload: Payload::Text(r#"{"id":1,"method":"EngineInfo","params":{}}"#.into()),
            };
            socket.send(Message::Binary(frame.encode().unwrap())).await.unwrap();
            socket.send(Message::Ping(b"still-connected".to_vec().into())).await.unwrap();
            let (mut pong, mut refusal) = (false, false);
            while !(pong && refusal) {
                match socket.next().await.unwrap().unwrap() {
                    Message::Pong(bytes) => {
                        assert_eq!(&bytes[..], b"still-connected");
                        pong = true;
                    }
                    Message::Binary(bytes) => {
                        let frame = Frame::decode(&bytes).unwrap();
                        let Payload::Text(text) = frame.payload else { panic!("expected a text reply") };
                        let reply: crate::ServerFrame = serde_json::from_str(&text).unwrap();
                        assert_eq!((reply.id, reply.err.as_deref()), (1, Some(DIRECT_ACCESS_REFUSED)));
                        refusal = true;
                    }
                    other => panic!("unexpected {other:?}"),
                }
            }
            let mut replies = crate::cloud_inference::request(workspace, zuse_protocol::cloud_gateway::InferenceRequest {
                id:"relay-request".into(), token:"exportable-grant".into(),operation:"models".into(),headers:Default::default(),body:serde_json::Value::Null,
            }).await.unwrap();
            let Message::Text(wire) = socket.next().await.unwrap().unwrap() else {panic!("expected relay request")};
            let wire: serde_json::Value = serde_json::from_str(&wire).unwrap();
            assert_eq!(wire["type"], zuse_protocol::cloud_gateway::INFERENCE_REQUEST);
            assert_eq!(wire["request"]["token"], "exportable-grant");
            socket.send(Message::Text(serde_json::json!({"type":zuse_protocol::cloud_gateway::INFERENCE_REPLY,"reply":{"id":"relay-request","status":200,"data":[111,107],"done":true}}).to_string().into())).await.unwrap();
            assert_eq!(replies.recv().await.unwrap().data, b"ok");
            drop(replies);

            // INF-24: a reader that goes away in the middle of its reply (a
            // Stop) is told to the server, by the request's id. The one above
            // had its whole reply, so nothing is said about it.
            let mut replies = crate::cloud_inference::request(workspace, zuse_protocol::cloud_gateway::InferenceRequest {
                id:"stopped-request".into(), token:"exportable-grant".into(),operation:"responses".into(),headers:Default::default(),body:serde_json::Value::Null,
            }).await.unwrap();
            let Message::Text(wire) = socket.next().await.unwrap().unwrap() else {panic!("expected relay request")};
            let wire: serde_json::Value = serde_json::from_str(&wire).unwrap();
            assert_eq!((&wire["type"], &wire["request"]["id"]), (&zuse_protocol::cloud_gateway::INFERENCE_REQUEST.into(), &"stopped-request".into()));
            socket.send(Message::Text(serde_json::json!({"type":zuse_protocol::cloud_gateway::INFERENCE_REPLY,"reply":{"id":"stopped-request","status":200,"data":[111],"done":false}}).to_string().into())).await.unwrap();
            assert_eq!(replies.recv().await.unwrap().data, b"o");
            drop(replies);
            let told = tokio::time::timeout(Duration::from_secs(1), socket.next()).await.expect("the server is told that nobody reads the reply any more");
            let Message::Text(told) = told.unwrap().unwrap() else {panic!("expected a cancel")};
            assert_eq!(serde_json::from_str::<serde_json::Value>(&told).unwrap(), serde_json::json!({"type":zuse_protocol::cloud_gateway::INFERENCE_CANCEL,"id":"stopped-request"}));

            cancel.cancel();
            guest.await.unwrap().unwrap();
        }).await.unwrap();
    }

    struct AnswersEngineInfo;
    #[async_trait::async_trait]
    impl RpcService for AnswersEngineInfo {
        async fn handle(
            &self,
            method: &str,
            _: serde_json::Value,
        ) -> Result<crate::RpcReply, RpcError> {
            assert_eq!(method, "EngineInfo");
            crate::RpcReply::value(&serde_json::json!({"deviceId":"team-computer"}))
        }
    }

    /// INVARIANT (prod 2026-12-21, a team's cloud Intern could not take an
    /// answer): a team computer's runtime answers a member the server
    /// granted edit, like a personal computer answers its owner. It refuses,
    /// at once and without dropping the computer's socket, a viewer, an
    /// empty actor and the organization itself. Before, it ignored every
    /// `client.open`, so the desktop's identity check timed out forever.
    #[tokio::test]
    async fn organization_runtime_answers_an_edit_member_and_refuses_the_rest() {
        use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let workspace = "workspace-team-direct";
        let grant = Grant {
            workspace_id: workspace.into(),
            ws_url: format!(
                "ws://{}/v1/cloud/workspaces/{workspace}/gateway",
                listener.local_addr().unwrap()
            ),
            protocol: RUST_PROTOCOL.into(),
            rpc_protocol: RUST_RPC.into(),
            credential: "local-test".into(),
            generation: 1,
            gateway_epoch: 1,
            expires_at: millis() + 10_000,
            storage_binding: None,
        };
        let cancel = CancellationToken::new();
        let (connected, connection) = tokio::sync::oneshot::channel();
        let guest = tokio::spawn(serve_guest_connected(
            Arc::new(AnswersEngineInfo),
            grant,
            workspace,
            "organization:team",
            cancel.clone(),
            Some(connected),
        ));
        tokio::time::timeout(Duration::from_secs(5), async {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_hdr_async(stream, |_: &Request, mut response: Response| {
                response.headers_mut().insert("sec-websocket-protocol", RUST_PROTOCOL.parse().unwrap());
                Ok(response)
            }).await.unwrap();
            connection.await.unwrap();
            for (peer, actor, permission) in [
                ("member", "user-member", "edit"),
                ("viewer", "user-viewer", "view"),
                ("empty", "", "edit"),
                ("org", "organization:team", "edit"),
            ] {
                let open = serde_json::json!({"type":"client.open","connectionId":peer,"actorId":actor,"permission":permission});
                socket.send(Message::Text(open.to_string().into())).await.unwrap();
                let frame = Frame {
                    direction: Direction::Client,
                    connection_id: peer.into(),
                    payload: Payload::Text(r#"{"id":7,"method":"EngineInfo","params":{}}"#.into()),
                };
                socket.send(Message::Binary(frame.encode().unwrap())).await.unwrap();
            }
            let mut replies = HashMap::new();
            while replies.len() < 4 {
                let Message::Binary(bytes) = socket.next().await.unwrap().unwrap() else { continue };
                let frame = Frame::decode(&bytes).unwrap();
                let Payload::Text(text) = frame.payload else { panic!("expected a text reply") };
                let reply: crate::ServerFrame = serde_json::from_str(&text).unwrap();
                assert_eq!(reply.id, 7);
                replies.insert(frame.connection_id, reply);
            }
            assert_eq!(replies["member"].ok.as_ref().unwrap()["deviceId"], "team-computer");
            for refused in ["viewer", "empty", "org"] {
                assert_eq!(replies[refused].err.as_deref(), Some(DIRECT_ACCESS_REFUSED), "{refused}");
                assert!(replies[refused].ok.is_none(), "{refused}");
            }
            // The computer's socket is still up after the refusals.
            socket.send(Message::Ping(b"up".to_vec().into())).await.unwrap();
            loop {
                if let Message::Pong(bytes) = socket.next().await.unwrap().unwrap() {
                    assert_eq!(&bytes[..], b"up");
                    break;
                }
            }
            cancel.cancel();
            guest.await.unwrap().unwrap();
        }).await.unwrap();
    }

    #[test]
    fn direct_clients_need_edit_and_a_member_or_the_personal_owner() {
        // Personal: only the owner, only with edit.
        assert!(admits_direct_client("user-owner", "user-owner", "edit"));
        assert!(!admits_direct_client("user-owner", "user-other", "edit"));
        assert!(!admits_direct_client("user-owner", "user-owner", "view"));
        assert!(!admits_direct_client("", "", "edit"));
        // Team: any well-formed member the server granted edit.
        assert!(admits_direct_client(
            "organization:team",
            "user_01member",
            "edit"
        ));
        assert!(!admits_direct_client(
            "organization:team",
            "user_01member",
            "view"
        ));
        assert!(!admits_direct_client(
            "organization:team",
            "user_01member",
            ""
        ));
        assert!(!admits_direct_client("organization:team", "", "edit"));
        assert!(!admits_direct_client(
            "organization:team",
            "organization:team",
            "edit"
        ));
        assert!(!admits_direct_client(
            "organization:team",
            "user\nforged",
            "edit"
        ));
        assert!(!admits_direct_client(
            "organization:team",
            &"a".repeat(513),
            "edit"
        ));
        assert!(!admits_direct_client(
            "organization:",
            "user_01member",
            "edit"
        ));
    }

    #[test]
    fn a_control_from_a_newer_gateway_is_ignored_not_fatal() {
        assert!(matches!(
            serde_json::from_str::<Control>(r#"{"type":"runtime.someday","extra":1}"#).unwrap(),
            Control::Unknown
        ));
    }

    #[test]
    fn command_hint_control_parses_with_or_without_extra_fields() {
        for text in [
            r#"{"type":"runtime.command"}"#,
            r#"{"type":"runtime.command","reason":"mailbox"}"#,
        ] {
            assert!(matches!(
                serde_json::from_str::<Control>(text).unwrap(),
                Control::Command
            ));
        }
    }
}
#[cfg(test)]
mod handshake_tests {
    use super::*;
    #[test]
    fn temporary_gateway_statuses_do_not_claim_credentials_were_rejected() {
        for status in [409, 429, 500, 503, 504] {
            let error = tokio_tungstenite::tungstenite::Error::Http(
                tokio_tungstenite::tungstenite::http::Response::builder()
                    .status(status)
                    .body(None)
                    .unwrap(),
            );
            assert!(
                handshake_error(&error)
                    .to_string()
                    .contains("temporarily unavailable")
            );
        }
        for status in [401, 403] {
            let error = tokio_tungstenite::tungstenite::Error::Http(
                tokio_tungstenite::tungstenite::http::Response::builder()
                    .status(status)
                    .body(None)
                    .unwrap(),
            );
            assert!(
                handshake_error(&error)
                    .to_string()
                    .contains("authorization failed")
            );
        }
    }
}

#[cfg(test)]
mod compression_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio_tungstenite::tungstenite::handshake::server::{
        ErrorResponse, Request as WsRequest, Response as WsResponse,
    };

    struct EchoService;
    #[async_trait::async_trait]
    impl RpcService for EchoService {
        async fn handle(
            &self,
            _method: &str,
            params: serde_json::Value,
        ) -> Result<crate::RpcReply, RpcError> {
            crate::RpcReply::value(&params)
        }
    }

    async fn run_relay_roundtrip(accept_compression: bool) -> (usize, usize) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let client_to_runtime_wire = Arc::new(AtomicUsize::new(0));
        let runtime_to_client_wire = Arc::new(AtomicUsize::new(0));
        let c2r_counter = client_to_runtime_wire.clone();
        let r2c_counter = runtime_to_client_wire.clone();

        let server = tokio::spawn(async move {
            let mut runtime_ws = None;
            let mut client_ws = None;
            for _ in 0..2 {
                let (stream, _) = listener.accept().await.unwrap();
                let saw_query = Arc::new(std::sync::Mutex::new(false));
                let is_runtime = Arc::new(std::sync::Mutex::new(false));
                let q_flag = saw_query.clone();
                let r_flag = is_runtime.clone();
                let ws = tokio_tungstenite::accept_hdr_async(
                    stream,
                    move |req: &WsRequest,
                          mut res: WsResponse|
                          -> Result<WsResponse, ErrorResponse> {
                        if let Some(q) = req.uri().query() {
                            if q.contains("compression=deflate-stream-v1") {
                                *q_flag.lock().unwrap() = true;
                            }
                        }
                        if let Some(proto) = req.headers().get("sec-websocket-protocol") {
                            let s = proto.to_str().unwrap_or("");
                            if s.contains("runtime-cred") {
                                *r_flag.lock().unwrap() = true;
                            }
                            res.headers_mut()
                                .insert("sec-websocket-protocol", RUST_PROTOCOL.parse().unwrap());
                        }
                        if accept_compression && *q_flag.lock().unwrap() {
                            res.headers_mut().insert(
                                zuse_protocol::cloud_gateway::COMPRESSION_HEADER,
                                zuse_protocol::cloud_gateway::DEFLATE_STREAM_V1
                                    .parse()
                                    .unwrap(),
                            );
                        }
                        Ok(res)
                    },
                )
                .await
                .unwrap();
                if *is_runtime.lock().unwrap() {
                    runtime_ws = Some(ws);
                } else {
                    client_ws = Some(ws);
                }
            }
            let mut runtime_ws = runtime_ws.unwrap();
            let mut client_ws = client_ws.unwrap();
            let mut dec_c = accept_compression
                .then(|| crate::deflate_stream::DeflateStreamDecoder::new(MAX_FRAME + 1));
            let mut dec_r = accept_compression
                .then(|| crate::deflate_stream::DeflateStreamDecoder::new(MAX_FRAME + 1));
            let mut enc_c =
                accept_compression.then(crate::deflate_stream::DeflateStreamEncoder::new);
            let mut enc_r =
                accept_compression.then(crate::deflate_stream::DeflateStreamEncoder::new);

            runtime_ws
                .send(Message::Text(
                    r#"{"type":"client.open","connectionId":"c-1","actorId":"owner-1","permission":"edit"}"#
                        .into(),
                ))
                .await
                .unwrap();
            client_ws
                .send(Message::Text(
                    r#"{"_zuseGateway":"availability","state":"available","reset":false}"#.into(),
                ))
                .await
                .unwrap();

            loop {
                tokio::select! {
                    msg = client_ws.next() => match msg {
                        Some(Ok(Message::Text(t))) => {
                            c2r_counter.fetch_add(t.len(), Ordering::SeqCst);
                            let frame = Frame { direction: Direction::Client, connection_id: "c-1".into(), payload: Payload::Text(t.to_string()) }.encode().unwrap();
                            let out = encode_gateway_frame(&mut enc_r, GATEWAY_KIND_BINARY, &frame).unwrap().unwrap_or(Message::Binary(frame));
                            runtime_ws.send(out).await.unwrap();
                        }
                        Some(Ok(Message::Binary(b))) => {
                            c2r_counter.fetch_add(b.len(), Ordering::SeqCst);
                            let payload = if let Some(dec) = dec_c.as_mut().filter(|_| b.starts_with(b"ZD")) {
                                decode_gateway_binary(dec, &b).unwrap()
                            } else {
                                Payload::Binary(b.to_vec())
                            };
                            let frame = Frame { direction: Direction::Client, connection_id: "c-1".into(), payload }.encode().unwrap();
                            let out = encode_gateway_frame(&mut enc_r, GATEWAY_KIND_BINARY, &frame).unwrap().unwrap_or(Message::Binary(frame));
                            runtime_ws.send(out).await.unwrap();
                        }
                        _ => break,
                    },
                    msg = runtime_ws.next() => match msg {
                        Some(Ok(Message::Binary(b))) => {
                            r2c_counter.fetch_add(b.len(), Ordering::SeqCst);
                            let bytes = if let Some(dec) = dec_r.as_mut().filter(|_| b.starts_with(b"ZD")) {
                                let Payload::Binary(raw) = decode_gateway_binary(dec, &b).unwrap() else { panic!("expected binary ZUSE frame") };
                                raw
                            } else {
                                b.to_vec()
                            };
                            let frame = Frame::decode(&bytes).unwrap();
                            let out = match frame.payload {
                                Payload::Text(t) => encode_gateway_frame(&mut enc_c, GATEWAY_KIND_TEXT, t.as_bytes()).unwrap().unwrap_or(Message::Text(t.into())),
                                Payload::Binary(bin) => encode_gateway_frame(&mut enc_c, GATEWAY_KIND_BINARY, &bin).unwrap().unwrap_or(Message::Binary(bin.into())),
                            };
                            client_ws.send(out).await.unwrap();
                        }
                        _ => break,
                    }
                }
            }
        });

        let ws_url = format!("ws://{addr}/v1/cloud/workspaces/ws-1/gateway");
        let cancel = CancellationToken::new();
        let guest_cancel = cancel.clone();
        let runtime_grant = Grant {
            workspace_id: "ws-1".into(),
            ws_url: ws_url.clone(),
            protocol: RUST_PROTOCOL.into(),
            rpc_protocol: RUST_RPC.into(),
            credential: "runtime-cred".into(),
            generation: 1,
            gateway_epoch: 1,
            expires_at: millis() + 60_000,
            storage_binding: None,
        };
        let guest = tokio::spawn(async move {
            let _ = serve_guest(
                Arc::new(EchoService),
                runtime_grant,
                "ws-1",
                "owner-1",
                guest_cancel,
            )
            .await;
        });

        let client_grant = Grant {
            workspace_id: "ws-1".into(),
            ws_url,
            protocol: RUST_PROTOCOL.into(),
            rpc_protocol: RUST_RPC.into(),
            credential: "client-cred".into(),
            generation: 1,
            gateway_epoch: 1,
            expires_at: millis() + 60_000,
            storage_binding: None,
        };
        let conn = connect(client_grant, "ws-1", cancel.clone()).await.unwrap();
        let payload = serde_json::json!({
            "items": (0..20).map(|i| serde_json::json!({
                "id": format!("msg-{i}"),
                "role": "assistant",
                "text": "Cloud gateway streaming RPC delta payload with shared structure and keys."
            })).collect::<Vec<_>>()
        });
        for _ in 0..3 {
            let res = conn.client.call("Echo", payload.clone()).await.unwrap();
            assert_eq!(res, payload);
        }
        cancel.cancel();
        let _ = guest.await;
        server.abort();
        (
            client_to_runtime_wire.load(Ordering::SeqCst),
            runtime_to_client_wire.load(Ordering::SeqCst),
        )
    }

    #[tokio::test]
    async fn gateway_negotiates_deflate_and_falls_back_when_server_omits_header() {
        let (raw_c2r, raw_r2c) = run_relay_roundtrip(false).await;
        let (comp_c2r, comp_r2c) = run_relay_roundtrip(true).await;
        let raw_total = raw_c2r + raw_r2c;
        let comp_total = comp_c2r + comp_r2c;
        assert!(
            comp_total < raw_total / 2,
            "expected >50% reduction: raw={raw_total} (c2r={raw_c2r}, r2c={raw_r2c}) compressed={comp_total} (c2r={comp_c2r}, r2c={comp_r2c})"
        );
        println!(
            "MEASURED_PR5_GATEWAY raw={raw_total} (c2r={raw_c2r},r2c={raw_r2c}) compressed={comp_total} (c2r={comp_c2r},r2c={comp_r2c})"
        );
    }
}

#[cfg(test)]
mod pump_tests {
    use super::*;
    use tokio_tungstenite::{
        WebSocketStream,
        tungstenite::protocol::{CloseFrame, Role, frame::coding::CloseCode},
    };

    type Socket = WebSocketStream<tokio::io::DuplexStream>;
    async fn pair() -> (Socket, Socket) {
        let (a, b) = tokio::io::duplex(1 << 20);
        (
            WebSocketStream::from_raw_socket(a, Role::Client, None).await,
            WebSocketStream::from_raw_socket(b, Role::Server, None).await,
        )
    }
    struct Running {
        gateway: Socket,
        incoming: mpsc::Receiver<String>,
        outgoing: mpsc::Sender<String>,
        end: tokio::task::JoinHandle<PumpEnd>,
    }
    async fn start(capacity: usize) -> Running {
        let (desktop, gateway) = pair().await;
        let (input, incoming) = mpsc::channel(capacity);
        let (outgoing, out) = mpsc::channel(8);
        let end = tokio::spawn(pump_until_end(
            desktop,
            input,
            out,
            None,
            None,
            CancellationToken::new(),
            false,
            None,
        ));
        Running {
            gateway,
            incoming,
            outgoing,
            end,
        }
    }

    #[tokio::test]
    async fn the_gateway_close_code_and_reason_are_reported() {
        let mut run = start(8).await;
        run.gateway
            .close(Some(CloseFrame {
                code: CloseCode::from(4104),
                reason: "workspace gateway backpressure".into(),
            }))
            .await
            .unwrap();
        let end = tokio::time::timeout(Duration::from_secs(5), run.end)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            end,
            PumpEnd::Closed {
                code: Some(4104),
                reason: "workspace gateway backpressure".into()
            }
        );
        assert_eq!(end.code(), "closed_by_gateway");
    }

    #[test]
    fn a_paused_computer_close_is_logged_as_paused() {
        let end = PumpEnd::closed(Some(CloseFrame {
            code: CloseCode::from(4103),
            reason: "workspace paused".into(),
        }));
        assert_eq!(end.code(), "workspace_paused");
    }

    #[test]
    fn a_long_close_reason_is_truncated_for_the_log() {
        let end = PumpEnd::closed(Some(CloseFrame {
            code: CloseCode::from(4000),
            reason: "é".repeat(100).into(),
        }));
        let PumpEnd::Closed { reason, .. } = end else {
            panic!("closed");
        };
        assert!(reason.len() <= CLOSE_REASON_LOG_BYTES && !reason.is_empty());
    }

    /// REGRESSION GUARD (2026-12-10): a busy RPC client for 2 s ended the
    /// channel during a transcript replay. A short stall now waits, and
    /// outgoing frames keep flowing meanwhile.
    #[tokio::test(start_paused = true)]
    async fn a_briefly_busy_rpc_client_slows_the_socket_instead_of_ending_it() {
        let mut run = start(1).await;
        for n in 0..5 {
            run.gateway
                .send(Message::Text(format!("frame-{n}").into()))
                .await
                .unwrap();
        }
        // The client is busy for 5 s: well past the old 2 s limit.
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert!(!run.end.is_finished());
        // Outgoing frames are still written while a delivery waits.
        run.outgoing.send("request".into()).await.unwrap();
        let echoed = tokio::time::timeout(Duration::from_secs(1), run.gateway.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(echoed, Message::Text("request".into()));
        for n in 0..5 {
            assert_eq!(run.incoming.recv().await.unwrap(), format!("frame-{n}"));
        }
        assert!(!run.end.is_finished());
    }

    #[tokio::test(start_paused = true)]
    async fn an_rpc_client_stalled_past_the_limit_ends_the_channel() {
        let mut run = start(1).await;
        for n in 0..3 {
            run.gateway
                .send(Message::Text(format!("frame-{n}").into()))
                .await
                .unwrap();
        }
        let end = tokio::time::timeout(INPUT_STALL_LIMIT * 2, run.end)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(end, PumpEnd::ClientStalled);
        drop(run.incoming);
    }

    #[tokio::test(start_paused = true)]
    async fn a_stalled_binary_consumer_ends_the_channel_instead_of_dropping_frames() {
        let (a, b) = tokio::io::duplex(64 * 1024);
        let (desktop, gateway) = tokio::join!(
            tokio_tungstenite::client_async("ws://localhost/", a),
            tokio_tungstenite::accept_async(b),
        );
        let desktop = desktop.unwrap().0;
        let mut gateway = gateway.unwrap();
        let (input, _incoming) = mpsc::channel(8);
        let (_outgoing, out) = mpsc::channel(8);
        let (bin_tx, _bin_rx) = mpsc::channel(1);
        let end = tokio::spawn(pump_until_end(
            desktop,
            input,
            out,
            Some(bin_tx),
            None,
            CancellationToken::new(),
            false,
            None,
        ));
        for n in 0..3u32 {
            let wire = BinaryTunnelFrame::Data {
                stream_id: 1,
                payload: vec![n as u8; 16],
            }
            .encode()
            .unwrap();
            gateway.send(Message::Binary(wire)).await.unwrap();
        }
        let end = tokio::time::timeout(INPUT_STALL_LIMIT * 2, end)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(end, PumpEnd::ClientStalled);
    }
}

#[cfg(test)]
mod liveness_tests {
    use super::*;
    use std::time::Instant;

    /// Drive the heartbeat on its real tick for `span`, with the far end
    /// answering (`answering`) each ping at once.
    fn run(
        liveness: &mut Liveness,
        start: Instant,
        span: Duration,
        answering: bool,
    ) -> Vec<Heartbeat> {
        let mut seen = Vec::new();
        let mut now = start;
        while now < start + span {
            now += HEARTBEAT_TICK;
            let beat = liveness.tick(now);
            if beat == Heartbeat::Ping && answering {
                liveness.received(now);
            }
            seen.push(beat);
        }
        seen
    }

    /// INVARIANT: an idle stream is kept alive by ping. A socket with no
    /// traffic but a far end that answers pings stays up indefinitely; it is
    /// never reconnected for being quiet.
    #[test]
    fn an_idle_socket_that_answers_pings_is_kept() {
        let start = Instant::now();
        let mut liveness = Liveness::new(start);
        let beats = run(&mut liveness, start, Duration::from_secs(600), true);
        assert!(
            !beats.contains(&Heartbeat::Reconnect),
            "an idle socket was dropped"
        );
        let pings = beats.iter().filter(|b| **b == Heartbeat::Ping).count();
        assert!(
            pings >= 600 / PING_AFTER.as_secs() as usize - 1,
            "pings: {pings}"
        );
    }

    /// A half-open socket (the far end gone without a close) is replaced
    /// within the silence limit, not left to look connected.
    #[test]
    fn a_silent_socket_is_replaced_at_the_silence_limit() {
        let start = Instant::now();
        let mut liveness = Liveness::new(start);
        let beats = run(&mut liveness, start, SILENCE_LIMIT, false);
        assert_eq!(beats.last(), Some(&Heartbeat::Reconnect));
        assert!(!beats[..beats.len() - 1].contains(&Heartbeat::Reconnect));
    }

    /// A machine that slept holds a socket the gateway already dropped: the
    /// first late tick reconnects at once instead of waiting for silence.
    #[test]
    fn a_tick_after_a_sleep_reconnects_at_once() {
        let start = Instant::now();
        let mut liveness = Liveness::new(start);
        assert_eq!(liveness.tick(start + HEARTBEAT_TICK), Heartbeat::Idle);
        assert_eq!(
            liveness.tick(start + HEARTBEAT_TICK + PAUSE_GAP),
            Heartbeat::Reconnect
        );
    }
}
