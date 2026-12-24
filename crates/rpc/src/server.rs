//! Server side: dispatch loop over string frames + the WebSocket acceptor.

use std::collections::HashMap;
use std::sync::Arc;

use futures::{SinkExt, StreamExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, mpsc};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::handshake::server::{
    ErrorResponse, Request as HandshakeRequest, Response as HandshakeResponse,
};
use tokio_tungstenite::tungstenite::http::StatusCode;

use crate::{ClientFrame, RpcError, RpcReply, RpcService, RpcStreamItem, ServerFrame};

// Bound initial transcript materialization per connection, separately from
// long-lived watches. A queued request must wait before opening its document.
const HISTORY_OPEN_CONCURRENCY: usize = 5;
// Full-history frames can each contain megabytes; hundreds of queued frames
// defeat admission control even after their request tasks finish sending.
const SOCKET_OUTPUT_CAPACITY: usize = 8;

// Dropping an AbortHandle does not cancel its task. Connection teardown must
// own cancellation even when its dispatcher future is itself aborted.
#[derive(Default)]
struct RequestTasks(HashMap<u64, tokio::task::AbortHandle>);
impl Drop for RequestTasks {
    fn drop(&mut self) {
        for task in self.0.values() {
            task.abort();
        }
    }
}

/// Serve one connection: read client frames from `inbound`, write server frames to `out`.
/// Returns when `inbound` closes; all in-flight request tasks are aborted on exit.
pub async fn serve_connection(
    service: Arc<dyn RpcService>,
    out: mpsc::Sender<String>,
    inbound: mpsc::Receiver<String>,
) {
    serve_connection_inner(service, crate::output::Output::Plain(out), inbound).await;
}

pub async fn serve_connection_bounded(
    service: Arc<dyn RpcService>,
    out: mpsc::Sender<crate::OutputFrame>,
    inbound: mpsc::Receiver<String>,
    byte_limit: usize,
) {
    serve_connection_inner(
        service,
        crate::output::Output::bounded(out, byte_limit),
        inbound,
    )
    .await;
}

async fn serve_connection_inner(
    service: Arc<dyn RpcService>,
    out: crate::output::Output,
    mut inbound: mpsc::Receiver<String>,
) {
    let mut service = match service.capture_connection().await {
        Ok(Some(captured)) => captured,
        Ok(None) => service,
        Err(_) => return,
    };
    let mut capture_allowed = true;
    let mut running = RequestTasks::default();
    let history_openings = Arc::new(Semaphore::new(HISTORY_OPEN_CONCURRENCY));
    loop {
        let lifetime = service.connection_lifetime();
        let payload = tokio::select! {biased; _=async {if let Some(token)=lifetime {token.cancelled().await}else{std::future::pending::<()>().await}}=>break,value=inbound.recv()=>match value{Some(payload)=>payload,None=>break}};
        // ndjson: a transport may batch several frames per message.
        for line in payload.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let frame: ClientFrame = match serde_json::from_str(line) {
                Ok(frame) => frame,
                Err(err) => {
                    tracing::warn!(error = %err, "rpc: dropping malformed client frame");
                    continue;
                }
            };
            running.0.retain(|_, task| !task.is_finished());
            if frame.cancel {
                if let Some(task) = running.0.remove(&frame.id) {
                    task.abort();
                }
                continue;
            }
            let Some(method) = frame.method else {
                tracing::warn!(id = frame.id, "rpc: frame has neither method nor cancel");
                continue;
            };
            if method == "zuse.captureOperation" {
                let result = if !capture_allowed {
                    Err(RpcError::BadParams(
                        "Capture must start on a fresh upload connection.".into(),
                    ))
                } else {
                    service
                        .capture_operation(
                            frame
                                .params
                                .get("profileBinding")
                                .and_then(|value| value.as_str())
                                .map(str::to_owned),
                        )
                        .await
                };
                capture_allowed = false;
                let reply = match result {
                    Ok(Some(captured)) => {
                        service = captured;
                        ServerFrame {
                            id: frame.id,
                            ok: Some(serde_json::json!({"captured":true})),
                            ..Default::default()
                        }
                    }
                    Ok(None) => ServerFrame {
                        id: frame.id,
                        ok: Some(serde_json::json!({"captured":false})),
                        ..Default::default()
                    },
                    Err(error) => ServerFrame {
                        id: frame.id,
                        err: Some(error.to_string()),
                        ..Default::default()
                    },
                };
                if let Ok(permit) = out.reserve().await {
                    if let Ok(text) = serde_json::to_string(&reply) {
                        let _ = permit.send(text).await;
                    }
                }
                continue;
            }
            if !matches!(
                method.as_str(),
                crate::methods::ENGINE_INFO
                    | crate::methods::LOCAL_DEVICE
                    | crate::methods::ENGINE_READY
            ) {
                capture_allowed = false;
            }
            let task = tokio::spawn(handle_request(
                service.clone(),
                out.clone(),
                frame.id,
                method,
                frame.params,
                history_openings.clone(),
            ));
            if let Some(previous) = running.0.insert(frame.id, task.abort_handle()) {
                previous.abort();
            }
        }
    }
}

async fn handle_request(
    service: Arc<dyn RpcService>,
    out: crate::output::Output,
    id: u64,
    method: String,
    params: serde_json::Value,
    history_openings: Arc<Semaphore>,
) {
    let mut opening = if method == crate::methods::WATCH_DOC_MESSAGES {
        match history_openings.acquire_owned().await {
            Ok(permit) => Some(permit),
            Err(_) => return,
        }
    } else {
        None
    };
    let send = |frame: ServerFrame| {
        let out = out.clone();
        async move {
            let permit = out.reserve().await.map_err(|_| RpcError::Closed)?;
            match serde_json::to_string(&frame) {
                Ok(json) => {
                    permit.send(json).await.map_err(|_| RpcError::Closed)?;
                    Ok(())
                }
                Err(err) => {
                    tracing::error!(error = %err, "rpc: failed to serialize server frame");
                    Err(RpcError::Closed)
                }
            }
        }
    };
    let mut stream = match service.handle(&method, params).await {
        Ok(RpcReply::Value(value)) => {
            let _ = send(ServerFrame {
                id,
                ok: Some(value),
                ..Default::default()
            })
            .await;
            return;
        }
        Ok(RpcReply::Stream(stream)) => stream
            .map(|value| {
                let pending = value.get("historyPending").and_then(|v| v.as_bool()) == Some(true);
                let item = RpcStreamItem::new(value);
                if pending { item.initializing() } else { item }
            })
            .boxed(),
        Ok(RpcReply::TypedStream(stream)) => stream,
        Err(err) => {
            let _ = send(ServerFrame {
                id,
                err: Some(err.to_string()),
                ..Default::default()
            })
            .await;
            return;
        }
    };
    if method == crate::methods::WATCH_CHECKOUT_CHANGE_REQUEST
        && send(ServerFrame {
            id,
            ok: Some(serde_json::json!({"stream": true})),
            ..Default::default()
        })
        .await
        .is_err()
    {
        return;
    }
    while let Some(item) = stream.next().await {
        let pending = item.initialization_pending;
        // Poll first: idle subscriptions must never hold output capacity.
        let Ok(permit) = out.reserve().await else {
            return;
        };
        let json = match item.encode(id) {
            Ok(json) => json,
            Err(err) => {
                drop(permit);
                tracing::error!(error = %err, "rpc: failed to serialize stream item");
                let _ = send(ServerFrame {
                    id,
                    err: Some(format!("serialize response: {err}")),
                    ..Default::default()
                })
                .await;
                return;
            }
        };
        if permit.send(json).await.is_err() {
            return;
        }
        // An opening preview retains its slot through full hydration. Idle
        // established watches must not monopolize history-opening admission.
        if !pending {
            opening.take();
        }
    }
    let _ = send(ServerFrame {
        id,
        done: true,
        ..Default::default()
    })
    .await;
}

/// Accept WebSocket connections forever, serving each with `service`.
pub async fn serve_ws_listener(listener: TcpListener, service: Arc<dyn RpcService>) {
    loop {
        match listener.accept().await {
            Ok((stream, peer)) => {
                tracing::debug!(%peer, "rpc: connection accepted");
                tokio::spawn(serve_ws_socket(stream, service.clone()));
            }
            Err(err) => {
                tracing::warn!(error = %err, "rpc: accept failed");
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        }
    }
}

/// The WebSocket handshake of a local client. `None` when it isn't one.
async fn accept_local(stream: TcpStream) -> Option<WebSocketStream<TcpStream>> {
    // Native viewports dial this socket with a bare `connect_async` and send
    // no `Origin` header. A browser always attaches `Origin` to a WebSocket
    // handshake and cannot forge or suppress it from script, and WebSockets
    // are exempt from the Same-Origin Policy — so only rejecting any handshake
    // that carries `Origin` keeps a page the user happens to visit from
    // reaching this local socket. Keep this check.
    //
    // The large `Err` (ErrorResponse) is the shape tungstenite's Callback
    // trait requires; it can't be boxed away here.
    #[allow(clippy::result_large_err)]
    let reject_cross_origin = |req: &HandshakeRequest, resp: HandshakeResponse| {
        if let Some(origin) = req.headers().get("origin") {
            tracing::warn!(
                origin = %String::from_utf8_lossy(origin.as_bytes()),
                "rpc: rejecting handshake carrying an Origin header (cross-origin browser dial)"
            );
            let mut err = ErrorResponse::new(Some("origin not allowed on local IPC".to_string()));
            *err.status_mut() = StatusCode::FORBIDDEN;
            return Err(err);
        }
        Ok(resp)
    };
    tokio_tungstenite::accept_hdr_async(stream, reject_cross_origin)
        .await
        .inspect_err(|err| tracing::warn!(error = %err, "rpc: websocket handshake failed"))
        .ok()
}

/// Accept a local client whose requests another engine answers, and carry its
/// frames as they are. The same clients are refused as by an engine's own port.
pub async fn accept_ws_frames(
    stream: TcpStream,
) -> Option<(mpsc::Sender<String>, mpsc::Receiver<String>)> {
    Some(crate::client::carry_frames(accept_local(stream).await?))
}

async fn serve_ws_socket(stream: TcpStream, service: Arc<dyn RpcService>) {
    let Some(ws) = accept_local(stream).await else {
        return;
    };
    let service = match service.capture_connection().await {
        Ok(Some(captured)) => captured,
        Ok(None) => service,
        Err(_) => return,
    };
    let actor = service.connection_lifetime();
    let actor_for_pump = actor.clone();
    let (mut sink, mut ws_stream) = ws.split();
    let (out_tx, mut out_rx) = mpsc::channel::<String>(SOCKET_OUTPUT_CAPACITY);
    let (in_tx, in_rx) = mpsc::channel::<String>(256);

    // Pump: socket <-> string channels. Ends when either side closes.
    let pump = tokio::spawn(async move {
        loop {
            tokio::select! {biased;
                _=async {if let Some(actor)=&actor_for_pump {actor.cancelled().await}else{std::future::pending::<()>().await}}=>{
                    let _=sink.send(WsMessage::Close(Some(tokio_tungstenite::tungstenite::protocol::CloseFrame{code:tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode::Policy,reason:"workspace_actor_changed".into()}))).await;
                    break;
                },
                frame = out_rx.recv() => match frame {
                    Some(text) => {
                        if sink.send(WsMessage::Text(text)).await.is_err() {
                            break;
                        }
                    }
                    None => {
                        let _ = sink.send(WsMessage::Close(None)).await;
                        break;
                    }
                },
                message = ws_stream.next() => match message {
                    Some(Ok(WsMessage::Text(text))) => {
                        if in_tx.send(text).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(WsMessage::Close(_))) | Some(Err(_)) | None => break,
                    Some(Ok(_)) => {} // ping/pong/binary — ignored
                },
            }
        }
    });

    serve_connection(service, out_tx, in_rx).await;
    if actor.as_ref().is_some_and(|actor| actor.is_cancelled()) {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(1), pump).await;
    } else {
        pump.abort();
    }
}
