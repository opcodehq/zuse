//! Loopback ports of a connected computer, over the RPC connection its chats
//! use. Raw TCP, so a page keeps its own protocol: WebSockets, server-sent
//! events and TLS all pass unchanged.
//!
//! [`Tunnels`] is the running computer's side: `OpenPortTunnel` dials one
//! loopback port and streams what it sends; `WritePortTunnel` carries the
//! other direction. [`pipe`] is the viewing computer's side for one accepted
//! socket, and [`crate::forward::PortForward`] listens for them.
//!
//! Every tunnel has its own window: the host stops reading a port once
//! [`WINDOW_CHUNKS`] chunks are unacknowledged. Without it one stalled page
//! would fill its queue in the RPC client and stop every tunnel beside it.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures::StreamExt;
use std::{
    collections::HashMap,
    net::{Ipv4Addr, Ipv6Addr},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpStream, tcp::OwnedWriteHalf},
    sync::Semaphore,
};
use tokio_util::sync::CancellationToken;
use zuse_protocol::{OpenPortTunnelParams, PortTunnelItem, WritePortTunnelParams, methods};
use zuse_rpc::{RpcClient, RpcError, RpcReply};

/// Bytes read from the port for one stream item.
const CHUNK: usize = 32 * 1024;
/// Unacknowledged chunks one tunnel may have in flight. Kept well below the
/// RPC client's stream queue, so a slow reader never fills it.
const WINDOW_CHUNKS: usize = 64;
/// The viewer acknowledges in batches of this many chunks.
const ACK_EVERY: u32 = 16;
/// Bytes one write carries. Writes wait for their reply, so this bounds how
/// much an upload moves per round trip.
const WRITE_CHUNK: usize = 256 * 1024;
const MAX_TUNNELS: usize = 256;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// Dial loopback `port`; dev servers bind either family.
pub async fn connect_loopback(port: u16) -> std::io::Result<TcpStream> {
    let dial = async {
        match TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await {
            Ok(socket) => Ok(socket),
            Err(v4) => TcpStream::connect((Ipv6Addr::LOCALHOST, port))
                .await
                .map_err(|_| v4),
        }
    };
    tokio::time::timeout(CONNECT_TIMEOUT, dial)
        .await
        .unwrap_or_else(|_| Err(std::io::ErrorKind::TimedOut.into()))
}

struct Tunnel {
    /// `None` once the viewer finished sending.
    writer: tokio::sync::Mutex<Option<OwnedWriteHalf>>,
    window: Semaphore,
    /// The viewer finished sending.
    uploaded: CancellationToken,
    closed: CancellationToken,
}

/// The tunnels open into this computer.
#[derive(Clone, Default)]
pub struct Tunnels(Arc<Mutex<HashMap<String, Arc<Tunnel>>>>);

/// Owned by the reply stream: the tunnel ends when the stream is dropped,
/// which is also how a cancelled call or a lost connection closes it.
struct Open {
    tunnels: Tunnels,
    id: String,
    tunnel: Arc<Tunnel>,
}
impl Drop for Open {
    fn drop(&mut self) {
        self.tunnel.closed.cancel();
        self.tunnels.0.lock().unwrap().remove(&self.id);
    }
}

impl Tunnels {
    pub async fn open(&self, params: OpenPortTunnelParams) -> Result<RpcReply, RpcError> {
        let port = params.port;
        let socket = connect_loopback(port)
            .await
            .map_err(|_| RpcError::Failed(format!("Nothing is listening on port {port}.")))?;
        let _ = socket.set_nodelay(true);
        let (reader, writer) = socket.into_split();
        let id = uuid::Uuid::new_v4().to_string();
        let tunnel = Arc::new(Tunnel {
            writer: tokio::sync::Mutex::new(Some(writer)),
            window: Semaphore::new(WINDOW_CHUNKS),
            uploaded: CancellationToken::new(),
            closed: CancellationToken::new(),
        });
        {
            let mut open = self.0.lock().unwrap();
            if open.len() >= MAX_TUNNELS {
                return Err(RpcError::Failed(
                    "Too many connections are open to this computer's ports.".into(),
                ));
            }
            open.insert(id.clone(), tunnel.clone());
        }
        let open = Open {
            tunnels: self.clone(),
            id: id.clone(),
            tunnel,
        };
        let opened = futures::stream::iter(serde_json::to_value(PortTunnelItem::Opened { id }));
        let data = futures::stream::unfold(
            (open, Some(reader), vec![0; CHUNK]),
            |(open, reader, mut buffer)| async move {
                let Some(mut reader) = reader else {
                    // The port sent all it had but may still be reading: the
                    // tunnel lasts until the viewer has finished too.
                    open.tunnel.uploaded.cancelled().await;
                    return None;
                };
                open.tunnel.window.acquire().await.ok()?.forget();
                let read = reader.read(&mut buffer).await.ok()?;
                let (item, reader) = match read {
                    0 => (PortTunnelItem::Eof, None),
                    _ => (
                        PortTunnelItem::Data {
                            data: STANDARD.encode(&buffer[..read]),
                        },
                        Some(reader),
                    ),
                };
                Some((serde_json::to_value(item).ok()?, (open, reader, buffer)))
            },
        );
        Ok(RpcReply::Stream(opened.chain(data).boxed()))
    }

    pub async fn write(&self, params: WritePortTunnelParams) -> Result<(), RpcError> {
        let closed = || RpcError::Failed("This port connection has closed.".into());
        let tunnel = self
            .0
            .lock()
            .unwrap()
            .get(&params.tunnel_id)
            .cloned()
            .ok_or_else(closed)?;
        if params.ack > 0 {
            // Never more than one window, whatever a peer claims.
            let room = WINDOW_CHUNKS.saturating_sub(tunnel.window.available_permits());
            tunnel.window.add_permits(room.min(params.ack as usize));
        }
        if params.data.is_empty() && !params.eof {
            return Ok(());
        }
        let data = STANDARD
            .decode(&params.data)
            .map_err(|error| RpcError::BadParams(error.to_string()))?;
        let send = async {
            let mut writer = tunnel.writer.lock().await;
            let socket = writer.as_mut().ok_or_else(closed)?;
            socket.write_all(&data).await.map_err(|_| closed())?;
            if params.eof {
                let _ = socket.shutdown().await;
                *writer = None;
                tunnel.uploaded.cancel();
            }
            Ok(())
        };
        tokio::select! {
            _ = tunnel.closed.cancelled() => Err(closed()),
            sent = send => sent,
        }
    }
}

/// One tunnel as the viewing computer holds it.
pub struct RemotePort {
    client: Arc<RpcClient>,
    id: String,
    items: zuse_rpc::RpcSubscription,
}

impl RemotePort {
    /// Connect to `port` on the computer `client` talks to.
    pub async fn open(client: Arc<RpcClient>, port: u16) -> Result<Self, RpcError> {
        let mut items = client
            .subscribe_checked(
                methods::OPEN_PORT_TUNNEL,
                serde_json::json!({ "port": port }),
            )
            .await?;
        match next(&mut items).await {
            Some(PortTunnelItem::Opened { id }) => Ok(Self { client, id, items }),
            _ => Err(RpcError::Closed),
        }
    }

    /// The first bytes the port sends, if it sends any before closing.
    pub async fn first_bytes(&mut self) -> Option<Vec<u8>> {
        match next(&mut self.items).await? {
            PortTunnelItem::Data { data } => STANDARD.decode(data).ok(),
            PortTunnelItem::Opened { .. } | PortTunnelItem::Eof => None,
        }
    }

    /// Carry `socket` until both directions have ended or either side fails.
    pub async fn pipe(mut self, socket: TcpStream) {
        let _ = socket.set_nodelay(true);
        let (mut reader, mut writer) = socket.into_split();
        let upload = async {
            let mut buffer = vec![0; WRITE_CHUNK];
            loop {
                let read = reader.read(&mut buffer).await.ok()?;
                let sent = send(
                    &self.client,
                    WritePortTunnelParams {
                        tunnel_id: self.id.clone(),
                        data: STANDARD.encode(&buffer[..read]),
                        eof: read == 0,
                        ack: 0,
                    },
                );
                if let Err(error) = sent.await {
                    tracing::warn!(%error, "forwarded port connection dropped");
                    return None;
                }
                if read == 0 {
                    return Some(());
                }
            }
        };
        let download = async {
            let mut unacked = 0;
            while let Some(item) = next(&mut self.items).await {
                let data = match item {
                    PortTunnelItem::Data { data } => data,
                    // The browser learns the reply is over and can still send.
                    PortTunnelItem::Eof => {
                        let _ = writer.shutdown().await;
                        continue;
                    }
                    PortTunnelItem::Opened { .. } => return,
                };
                let Ok(data) = STANDARD.decode(data) else {
                    return;
                };
                if writer.write_all(&data).await.is_err() {
                    return;
                }
                unacked += 1;
                if unacked == ACK_EVERY {
                    unacked = 0;
                    let client = self.client.clone();
                    let ack = WritePortTunnelParams {
                        tunnel_id: self.id.clone(),
                        data: String::new(),
                        eof: false,
                        ack: ACK_EVERY,
                    };
                    // Not awaited: a round trip per batch would cap the speed.
                    tokio::spawn(async move { send(&client, ack).await });
                }
            }
        };
        tokio::pin!(download);
        tokio::select! {
            _ = &mut download => {}
            // The browser finished sending; the reply may still be coming.
            sent = upload => if sent.is_some() { download.await },
        }
    }
}

async fn next(items: &mut zuse_rpc::RpcSubscription) -> Option<PortTunnelItem> {
    serde_json::from_value(items.recv().await?).ok()
}

async fn send(client: &RpcClient, params: WritePortTunnelParams) -> Result<(), RpcError> {
    let params =
        serde_json::to_value(params).map_err(|error| RpcError::BadParams(error.to_string()))?;
    client.call(methods::WRITE_PORT_TUNNEL, params).await?;
    Ok(())
}
