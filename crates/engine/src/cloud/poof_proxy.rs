//! Direct binary Poof desktop proxy over the cloud gateway WebSocket.
//!
//! Replaces `ssh -L` -> `zuse ssh-proxy` -> Base64-in-JSON -> `sshd` -> Python
//! `control.py` with raw binary frames multiplexed on the existing gateway
//! socket, and routes `/stream` and `/v2/stream` straight to `zuse-display`
//! (`127.0.0.1:6901`) to skip the Python HTTP proxy on every video frame.
use anyhow::{Context as _, Result};
use std::{
    collections::HashMap,
    path::PathBuf,
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::{TcpListener, TcpStream},
    sync::mpsc,
};
use tokio_util::sync::CancellationToken;
use zuse_protocol::cloud_gateway::{
    BINARY_TUNNEL_MAX_CHUNK, BinaryTunnelFrame, BinaryTunnelTarget,
};
use zuse_rpc::RpcError;

const MONITOR_BIN: &str = "/usr/local/bin/zuse-monitor";
const MAX_HEAD_BYTES: usize = 16 * 1024;

struct ActiveLink {
    outgoing: mpsc::Sender<Vec<u8>>,
    streams: Arc<Mutex<HashMap<u32, mpsc::Sender<Vec<u8>>>>>,
    cancel: CancellationToken,
}

/// Multiplexes local loopback TCP connections onto the active cloud gateway
/// binary side-channel. Survives gateway reconnects by replacing its link.
#[derive(Default)]
pub struct BinaryMux {
    next_id: AtomicU32,
    active: Mutex<Option<Arc<ActiveLink>>>,
}

impl BinaryMux {
    pub fn new() -> Self {
        Self {
            next_id: AtomicU32::new(1),
            active: Mutex::new(None),
        }
    }

    /// Attach a fresh gateway binary link, retiring any previous one.
    pub fn attach(&self, link: zuse_rpc::cloud::BinaryLink) {
        let cancel = CancellationToken::new();
        let streams: Arc<Mutex<HashMap<u32, mpsc::Sender<Vec<u8>>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let active = Arc::new(ActiveLink {
            outgoing: link.outgoing,
            streams: streams.clone(),
            cancel: cancel.clone(),
        });
        if let Some(previous) = self.active.lock().unwrap().replace(active) {
            previous.cancel.cancel();
            previous.streams.lock().unwrap().clear();
        }
        let mut incoming = link.incoming;
        tokio::spawn(async move {
            loop {
                let bytes = tokio::select! {
                    _ = cancel.cancelled() => break,
                    next = incoming.recv() => match next {
                        Some(b) => b,
                        None => break,
                    },
                };
                let Some(frame) = BinaryTunnelFrame::decode(&bytes) else {
                    continue;
                };
                match frame {
                    BinaryTunnelFrame::Data { stream_id, payload } => {
                        let tx = streams.lock().unwrap().get(&stream_id).cloned();
                        if let Some(tx) = tx {
                            let sent = tokio::select! {
                                _ = cancel.cancelled() => break,
                                res = tx.send(payload) => res,
                            };
                            if sent.is_err() {
                                streams.lock().unwrap().remove(&stream_id);
                            }
                        }
                    }
                    BinaryTunnelFrame::Close { stream_id } => {
                        streams.lock().unwrap().remove(&stream_id);
                    }
                    BinaryTunnelFrame::Open { .. } => {}
                }
            }
            streams.lock().unwrap().clear();
        });
    }

    /// Detach the current link (e.g. when the gateway socket drops).
    pub fn detach(&self) {
        if let Some(previous) = self.active.lock().unwrap().take() {
            previous.cancel.cancel();
            previous.streams.lock().unwrap().clear();
        }
    }

    pub async fn open_stream(&self, target: BinaryTunnelTarget) -> Result<BinaryStream> {
        let active = self
            .active
            .lock()
            .unwrap()
            .clone()
            .context("Cloud binary transport is not connected.")?;
        let mut stream_id = self.next_id.fetch_add(1, Ordering::Relaxed);
        if stream_id == 0 {
            stream_id = self.next_id.fetch_add(1, Ordering::Relaxed);
        }
        let (tx, rx) = mpsc::channel::<Vec<u8>>(128);
        active.streams.lock().unwrap().insert(stream_id, tx);
        let open_wire = BinaryTunnelFrame::Open { stream_id, target }
            .encode()
            .context("Failed to encode binary tunnel open.")?;
        if active.outgoing.send(open_wire).await.is_err() {
            active.streams.lock().unwrap().remove(&stream_id);
            anyhow::bail!("Cloud binary transport closed.");
        }
        Ok(BinaryStream {
            stream_id,
            active,
            incoming: rx,
        })
    }
}

pub struct BinaryStream {
    stream_id: u32,
    active: Arc<ActiveLink>,
    incoming: mpsc::Receiver<Vec<u8>>,
}

impl BinaryStream {
    async fn recv(&mut self) -> Option<Vec<u8>> {
        self.incoming.recv().await
    }

    async fn send(&self, data: &[u8]) -> Result<()> {
        for chunk in data.chunks(BINARY_TUNNEL_MAX_CHUNK) {
            let wire = BinaryTunnelFrame::Data {
                stream_id: self.stream_id,
                payload: chunk.to_vec(),
            }
            .encode()
            .context("Binary tunnel chunk too large.")?;
            self.active
                .outgoing
                .send(wire)
                .await
                .map_err(|_| anyhow::anyhow!("Cloud binary transport closed."))?;
        }
        Ok(())
    }
}

impl Drop for BinaryStream {
    fn drop(&mut self) {
        self.active.streams.lock().unwrap().remove(&self.stream_id);
        if let Some(close) = (BinaryTunnelFrame::Close {
            stream_id: self.stream_id,
        })
        .encode()
        {
            let _ = self.active.outgoing.try_send(close);
        }
    }
}

/// Decide whether an incoming HTTP request from the local Poof viewer should go
/// straight to `zuse-display` (`6901`, skipping Python `control.py`) or to
/// `control.py` (`6912`), rewriting the Bearer token when bypassing `control.py`.
fn route_http_request(
    initial: &[u8],
    control_token: &str,
    display_token: Option<&str>,
) -> (BinaryTunnelTarget, Vec<u8>) {
    let Some(display_token) = display_token.filter(|t| !t.is_empty()) else {
        return (BinaryTunnelTarget::PoofControl, initial.to_vec());
    };
    let Some(head_end) = initial.windows(4).position(|w| w == b"\r\n\r\n") else {
        return (BinaryTunnelTarget::PoofControl, initial.to_vec());
    };
    let Ok(head_str) = std::str::from_utf8(&initial[..head_end]) else {
        return (BinaryTunnelTarget::PoofControl, initial.to_vec());
    };
    let mut lines = head_str.split("\r\n");
    let Some(request_line) = lines.next() else {
        return (BinaryTunnelTarget::PoofControl, initial.to_vec());
    };
    let is_video_stream =
        request_line.starts_with("GET /stream ") || request_line.starts_with("GET /v2/stream ");
    if !is_video_stream {
        return (BinaryTunnelTarget::PoofControl, initial.to_vec());
    }
    let expected_auth = format!("Bearer {control_token}");
    let mut rewritten = String::with_capacity(head_str.len() + 32);
    rewritten.push_str(request_line);
    let mut matched_auth = false;
    for line in lines {
        rewritten.push_str("\r\n");
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("authorization")
            && value.trim() == expected_auth
        {
            rewritten.push_str("Authorization: Bearer ");
            rewritten.push_str(display_token);
            matched_auth = true;
        } else {
            rewritten.push_str(line);
        }
    }
    if !matched_auth {
        return (BinaryTunnelTarget::PoofControl, initial.to_vec());
    }
    let mut out = rewritten.into_bytes();
    out.extend_from_slice(&initial[head_end..]);
    (BinaryTunnelTarget::PoofDisplay, out)
}

async fn handle_local_conn(
    mut socket: TcpStream,
    mux: Arc<BinaryMux>,
    token: Arc<String>,
    display_token: Option<Arc<String>>,
    cancel: CancellationToken,
) {
    let _ = socket.set_nodelay(true);
    let mut head = Vec::with_capacity(2048);
    let mut tmp = [0u8; 2048];
    loop {
        let n = tokio::select! {
            _ = cancel.cancelled() => return,
            res = tokio::time::timeout(Duration::from_secs(10), socket.read(&mut tmp)) => match res {
                Ok(Ok(0)) | Ok(Err(_)) | Err(_) => return,
                Ok(Ok(n)) => n,
            },
        };
        head.extend_from_slice(&tmp[..n]);
        if head.windows(4).any(|w| w == b"\r\n\r\n") || head.len() >= MAX_HEAD_BYTES {
            break;
        }
    }
    let (target, first_bytes) =
        route_http_request(&head, &token, display_token.as_deref().map(String::as_str));
    let remote = tokio::select! {
        _ = cancel.cancelled() => return,
        res = mux.open_stream(target) => res,
    };
    let Ok(mut remote) = remote else {
        return;
    };
    let sent_first = tokio::select! {
        _ = cancel.cancelled() => return,
        res = remote.send(&first_bytes) => res,
    };
    if sent_first.is_err() {
        return;
    }
    let (mut tcp_read, mut tcp_write) = socket.into_split();
    let mut read_buf = vec![0u8; BINARY_TUNNEL_MAX_CHUNK];
    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            res = tcp_read.read(&mut read_buf) => match res {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let sent = tokio::select! {
                        _ = cancel.cancelled() => break,
                        res = remote.send(&read_buf[..n]) => res,
                    };
                    if sent.is_err() {
                        break;
                    }
                }
            },
            chunk = remote.recv() => match chunk {
                Some(bytes) => {
                    let written = tokio::select! {
                        _ = cancel.cancelled() => break,
                        res = tcp_write.write_all(&bytes) => res,
                    };
                    if written.is_err() {
                        break;
                    }
                }
                None => break,
            },
        }
    }
    if !cancel.is_cancelled() {
        let _ = tokio::time::timeout(Duration::from_secs(1), tcp_write.shutdown()).await;
    }
}

/// Bind a loopback HTTP/WS proxy on `127.0.0.1:0` wired to `mux`.
/// Cancelling the returned token stops the listener and all active streams.
pub async fn open_local_proxy(
    mux: Arc<BinaryMux>,
    token: String,
    display_token: Option<String>,
) -> Result<(u16, CancellationToken)> {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let port = listener.local_addr()?.port();
    let cancel = CancellationToken::new();
    let stop = cancel.clone();
    let token = Arc::new(token);
    let display_token = display_token.map(Arc::new);
    tokio::spawn(async move {
        loop {
            let (socket, _) = tokio::select! {
                _ = stop.cancelled() => break,
                res = listener.accept() => match res {
                    Ok(pair) => pair,
                    Err(_) => break,
                },
            };
            tokio::spawn(handle_local_conn(
                socket,
                mux.clone(),
                token.clone(),
                display_token.clone(),
                stop.clone(),
            ));
        }
    });
    Ok((port, cancel))
}

/// Guest-side handler for `PoofAttach`: starts `zuse-monitor attach-control`
/// directly on loopback without `sshd`, returning both the control token and
/// (when available) the direct `zuse-display` password for `/stream` bypass.
pub async fn guest_attach() -> Result<serde_json::Value, RpcError> {
    if !std::path::Path::new(MONITOR_BIN).exists() {
        return Err(RpcError::Capability("poof_missing".into()));
    }
    let output = tokio::time::timeout(
        Duration::from_secs(45),
        tokio::process::Command::new(MONITOR_BIN)
            .arg("attach-control")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output(),
    )
    .await
    .map_err(|_| RpcError::Failed("The desktop took too long to start.".into()))?
    .map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            RpcError::Capability("poof_missing".into())
        } else {
            RpcError::Failed(format!("Could not start desktop: {e}"))
        }
    })?;
    if !output.status.success() {
        let code = output.status.code();
        let stderr = String::from_utf8_lossy(&output.stderr).to_ascii_lowercase();
        if matches!(code, Some(126 | 127))
            || (stderr.contains("zuse-monitor")
                && (stderr.contains("not found") || stderr.contains("no such file")))
        {
            return Err(RpcError::Capability("poof_missing".into()));
        }
        return Err(RpcError::Failed(
            "The desktop couldn't start on this computer.".into(),
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let token = stdout.lines().next().unwrap_or("").trim();
    if token.len() != 43
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(RpcError::Failed(
            "The desktop returned an invalid session token.".into(),
        ));
    }
    let display_token = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/home/zuse"))
        .join(".local/state/zuse-monitor/password");
    let display_token = std::fs::read_to_string(display_token)
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    Ok(serde_json::json!({
        "token": token,
        "displayToken": display_token,
        "directBinary": true,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_stream_requests_bypass_python_control_and_rewrite_auth() {
        let req = b"GET /v2/stream HTTP/1.1\r\nHost: 127.0.0.1:9999\r\nAuthorization: Bearer ctrl-tok\r\n\r\n";
        let (target, out) = route_http_request(req, "ctrl-tok", Some("disp-tok"));
        assert_eq!(target, BinaryTunnelTarget::PoofDisplay);
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("Authorization: Bearer disp-tok\r\n"));
        assert!(!text.contains("ctrl-tok"));
    }

    #[test]
    fn control_websocket_and_html_stay_on_control_proxy() {
        let req = b"GET /control HTTP/1.1\r\nHost: 127.0.0.1:9999\r\nUpgrade: websocket\r\n\r\n";
        let (target, out) = route_http_request(req, "ctrl-tok", Some("disp-tok"));
        assert_eq!(target, BinaryTunnelTarget::PoofControl);
        assert_eq!(out, req);
    }

    #[test]
    fn mismatched_auth_header_does_not_bypass_control_proxy() {
        let req = b"GET /stream HTTP/1.1\r\nAuthorization: Bearer wrong\r\n\r\n";
        let (target, out) = route_http_request(req, "ctrl-tok", Some("disp-tok"));
        assert_eq!(target, BinaryTunnelTarget::PoofControl);
        assert_eq!(out, req);
    }

    #[tokio::test]
    async fn binary_mux_round_trips_stream_frames() {
        let (in_tx, in_rx) = mpsc::channel(16);
        let (out_tx, mut out_rx) = mpsc::channel(16);
        let mux = Arc::new(BinaryMux::new());
        mux.attach(zuse_rpc::cloud::BinaryLink {
            incoming: in_rx,
            outgoing: out_tx,
        });
        let mut stream = mux
            .open_stream(BinaryTunnelTarget::PoofDisplay)
            .await
            .unwrap();
        let open = BinaryTunnelFrame::decode(&out_rx.recv().await.unwrap()).unwrap();
        let BinaryTunnelFrame::Open { stream_id, target } = open else {
            panic!("expected Open");
        };
        assert_eq!(target, BinaryTunnelTarget::PoofDisplay);
        stream.send(b"hello").await.unwrap();
        let data = BinaryTunnelFrame::decode(&out_rx.recv().await.unwrap()).unwrap();
        assert_eq!(
            data,
            BinaryTunnelFrame::Data {
                stream_id,
                payload: b"hello".to_vec()
            }
        );
        in_tx
            .send(
                BinaryTunnelFrame::Data {
                    stream_id,
                    payload: b"world".to_vec(),
                }
                .encode()
                .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(stream.recv().await, Some(b"world".to_vec()));
        drop(stream);
        let close = BinaryTunnelFrame::decode(&out_rx.recv().await.unwrap()).unwrap();
        assert_eq!(close, BinaryTunnelFrame::Close { stream_id });
    }

    #[tokio::test]
    async fn cancelling_proxy_promptly_releases_stalled_local_writer() {
        let (in_tx, in_rx) = mpsc::channel(256);
        let (out_tx, mut out_rx) = mpsc::channel(256);
        let mux = Arc::new(BinaryMux::new());
        mux.attach(zuse_rpc::cloud::BinaryLink {
            incoming: in_rx,
            outgoing: out_tx,
        });
        let (port, cancel) = open_local_proxy(mux, "ctrl-tok".into(), Some("disp-tok".into()))
            .await
            .unwrap();
        // Connect a local viewer that sends a valid request then stops reading.
        let mut viewer = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        viewer
            .write_all(b"GET /v2/stream HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer ctrl-tok\r\n\r\n")
            .await
            .unwrap();
        let open = BinaryTunnelFrame::decode(&out_rx.recv().await.unwrap()).unwrap();
        let BinaryTunnelFrame::Open { stream_id, .. } = open else {
            panic!("expected Open");
        };
        // Consume the forwarded HTTP request frame.
        let _req = BinaryTunnelFrame::decode(&out_rx.recv().await.unwrap()).unwrap();
        // Flood the stalled viewer until its TCP buffers back up.
        let big = vec![0xABu8; BINARY_TUNNEL_MAX_CHUNK];
        let flood = tokio::spawn(async move {
            for _ in 0..256 {
                let wire = BinaryTunnelFrame::Data {
                    stream_id,
                    payload: big.clone(),
                }
                .encode()
                .unwrap();
                if in_tx.send(wire).await.is_err() {
                    break;
                }
            }
            in_tx
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        // Cancel the proxy while write_all is blocked; BinaryStream must drop promptly.
        cancel.cancel();
        let close = tokio::time::timeout(Duration::from_secs(2), async {
            while let Some(raw) = out_rx.recv().await {
                if BinaryTunnelFrame::decode(&raw) == Some(BinaryTunnelFrame::Close { stream_id }) {
                    return true;
                }
            }
            false
        })
        .await
        .expect("proxy did not release stalled writer promptly on cancel");
        assert!(close);
        drop(flood);
        drop(viewer);
    }
}
