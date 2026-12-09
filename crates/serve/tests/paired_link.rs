//! One link across real sockets: racing, moving between routes and resuming.
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{net::TcpListener, sync::mpsc, task::JoinHandle};
use tokio_util::sync::CancellationToken;
use zuse_remote::{Invitation, PairedTarget, Route, RouteKind, authority::Authority};
use zuse_rpc::{RpcClient, RpcError, RpcReply, RpcService, paired_link::PairedHost};
use zuse_serve::{BrowserServer, PairedSessions};

/// `Ticks` streams whatever the test feeds; `Count` records each execution.
struct Service {
    ticks: tokio::sync::Mutex<Option<mpsc::Receiver<Value>>>,
    executions: Arc<AtomicUsize>,
}
#[async_trait::async_trait]
impl RpcService for Service {
    async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
        match method {
            "Ticks" => {
                let mut ticks = self.ticks.lock().await.take().unwrap();
                Ok(RpcReply::Stream(Box::pin(async_stream(move || {
                    let next = ticks.try_recv().ok();
                    next
                }))))
            }
            "Count" => {
                self.executions.fetch_add(1, Ordering::SeqCst);
                RpcReply::value(&params)
            }
            zuse_rpc::methods::ENGINE_INFO => {
                RpcReply::value(&json!({"deviceId":"host","workspaceScope":"synced"}))
            }
            _ => RpcReply::value(&params),
        }
    }
}
fn async_stream(
    mut next: impl FnMut() -> Option<Value> + Send + 'static,
) -> impl futures::Stream<Item = Value> + Send {
    futures::stream::unfold((), move |()| {
        let value = next();
        async move {
            match value {
                Some(value) => Some((value, ())),
                None => {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    Some((json!({"idle":true}), ()))
                }
            }
        }
    })
}

struct Listener {
    origin: String,
    shutdown: CancellationToken,
    task: JoinHandle<anyhow::Result<()>>,
}
impl Listener {
    async fn stop(self) {
        self.shutdown.cancel();
        let _ = tokio::time::timeout(Duration::from_secs(3), self.task).await;
    }
}
struct Host {
    root: tempfile::TempDir,
    authority: Authority,
    invitation: Invitation,
    service: Arc<Service>,
    sessions: Arc<PairedSessions>,
    routes: tokio::sync::watch::Sender<Vec<Route>>,
    executions: Arc<AtomicUsize>,
    ticks: mpsc::Sender<Value>,
}
impl Host {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let authority = Authority::open(root.path()).unwrap();
        let (_, invitation) = authority.create("Phone").unwrap();
        let executions = Arc::new(AtomicUsize::new(0));
        let (ticks, receiver) = mpsc::channel(1024);
        Self {
            root,
            authority,
            invitation,
            service: Arc::new(Service {
                ticks: tokio::sync::Mutex::new(Some(receiver)),
                executions: executions.clone(),
            }),
            sessions: Arc::default(),
            routes: tokio::sync::watch::Sender::new(vec![]),
            executions,
            ticks,
        }
    }
    async fn listen(&self) -> Listener {
        let server = BrowserServer::new(self.service.clone(), BrowserServer::random_token(), None)
            .unwrap()
            .with_pairings(self.authority.clone(), "host")
            .with_paired_sessions(self.sessions.clone())
            .with_advertised_routes(self.routes.subscribe());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let shutdown = CancellationToken::new();
        let task = tokio::spawn(server.serve_with_shutdown(
            listener,
            self.root.path().to_path_buf(),
            None,
            shutdown.clone().cancelled_owned(),
        ));
        Listener {
            origin,
            shutdown,
            task,
        }
    }
    fn paired(&self, origin: &str) -> PairedHost {
        PairedHost::new(
            &PairedTarget::for_route(origin, self.invitation.clone()).unwrap(),
            None,
        )
    }
}
async fn within<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(20), future)
        .await
        .expect("timed out")
}
async fn wait_for(mut condition: impl FnMut() -> bool) {
    within(async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
}
fn client(channel: zuse_rpc::reconnect::Channel) -> RpcClient {
    RpcClient::new(channel.outgoing, channel.incoming)
}

#[tokio::test]
async fn a_lost_socket_resumes_on_another_route_without_gaps_or_repeats() {
    let host = Host::new().await;
    let first = host.listen().await;
    let second = host.listen().await;
    host.routes.send_replace(vec![Route {
        kind: RouteKind::Lan,
        origin: second.origin.clone(),
    }]);
    let paired = host.paired(&first.origin);
    let status = paired.status();
    let channel = within(paired.connect(CancellationToken::new()))
        .await
        .unwrap();
    let rpc = client(channel);
    let mut ticks = within(rpc.subscribe_scoped("Ticks", json!({})))
        .await
        .unwrap();
    for index in 0..50 {
        host.ticks.send(json!({"n":index})).await.unwrap();
    }
    let mut next = 0;
    let mut read_until = async |limit: i64| {
        while next < limit {
            let item = within(ticks.recv()).await.unwrap();
            if let Some(n) = item["n"].as_i64() {
                assert_eq!(n, next, "stream skipped or repeated an item");
                next += 1;
            }
        }
    };
    read_until(50).await;

    first.stop().await;
    for index in 50..100 {
        host.ticks.send(json!({"n":index})).await.unwrap();
    }
    assert_eq!(
        within(rpc.call("Count", json!({"after":"move"})))
            .await
            .unwrap(),
        json!({"after":"move"})
    );
    read_until(100).await;
    assert_eq!(host.executions.load(Ordering::SeqCst), 1);
    wait_for(|| {
        status
            .borrow()
            .as_ref()
            .is_some_and(|s| s.route.origin == second.origin)
    })
    .await;
    assert_eq!(host.sessions.len(), 1);
    second.stop().await;
}

#[tokio::test]
async fn revocation_ends_a_session_and_refuses_resume() {
    let host = Host::new().await;
    let listener = host.listen().await;
    let paired = host.paired(&listener.origin);
    let channel = within(paired.connect(CancellationToken::new()))
        .await
        .unwrap();
    let closed = channel.closed.clone();
    let rpc = client(channel);
    within(rpc.call("Count", json!({}))).await.unwrap();
    host.authority.revoke(&host.invitation.id).unwrap();
    wait_for(|| host.sessions.is_empty()).await;
    // Resume cannot succeed: the listener refuses the revoked pairing.
    tokio::time::timeout(Duration::from_secs(70), closed.cancelled())
        .await
        .expect("channel must close once resume is impossible");
    listener.stop().await;
}

#[tokio::test]
async fn a_new_client_still_works_with_a_host_that_predates_sessions() {
    // An older host answers the attach request as an ordinary unknown method.
    let root = tempfile::tempdir().unwrap();
    let invitation = Invitation::generate().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let secret = invitation.clone();
    let peer = tokio::spawn(async move {
        use futures::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        let Message::Binary(first) = socket.next().await.unwrap().unwrap() else {
            panic!("handshake")
        };
        let (mut channel, reply) = zuse_remote::accept(&secret.id, &secret.secret, &first).unwrap();
        socket.send(Message::Binary(reply)).await.unwrap();
        while let Some(Ok(Message::Binary(record))) = socket.next().await {
            let Some(bytes) = channel.open(&record).unwrap() else {
                continue;
            };
            let reply = if let Some(reply) = zuse_remote::heartbeat::response(&bytes).unwrap() {
                reply
            } else {
                let frame: zuse_rpc::ClientFrame = serde_json::from_slice(&bytes).unwrap();
                match frame.method.as_deref() {
                    Some("Echo") => serde_json::to_vec(&json!({"id":frame.id,"ok":frame.params})).unwrap(),
                    method => serde_json::to_vec(&json!({"id":frame.id,"err":format!("unknown method: {}", method.unwrap_or(""))})).unwrap(),
                }
            };
            for record in channel.seal(&reply).unwrap() {
                socket.send(Message::Binary(record)).await.unwrap();
            }
        }
    });
    let paired = PairedHost::new(
        &PairedTarget::for_route(&origin, invitation).unwrap(),
        Some(root.path()),
    );
    let status = paired.status();
    let channel = within(paired.connect(CancellationToken::new()))
        .await
        .unwrap();
    assert!(channel.engine_info.is_none());
    assert!(!status.borrow().as_ref().unwrap().resumable);
    assert_eq!(
        within(client(channel).call("Echo", json!(7)))
            .await
            .unwrap(),
        json!(7)
    );
    peer.abort();
}

#[tokio::test]
async fn paired_link_negotiates_deflate_dict_and_transfers_compressed_payloads() {
    let host = Host::new().await;
    let listener = host.listen().await;
    let paired = host.paired(&listener.origin);
    let status = paired.status();
    let channel = within(paired.connect(CancellationToken::new()))
        .await
        .unwrap();
    let st = status.borrow().clone().unwrap();
    assert!(st.resumable);
    assert!(st.compressed);
    let payload = json!({
        "chatId": "chat-1",
        "deviceId": "dev-1",
        "workspaceId": "ws-1",
        "status": "working",
        "transcript": {
            "frame": {
                "append": [
                    {
                        "id": "m1",
                        "role": "assistant",
                        "parts": [
                            {"kind": "text", "id": "p1", "text": "Streaming assistant response payload across paired-link session."}
                        ]
                    }
                ]
            }
        }
    });
    assert_eq!(
        within(client(channel).call("Echo", payload.clone()))
            .await
            .unwrap(),
        payload
    );
    listener.stop().await;
}

#[tokio::test]
async fn paired_link_falls_back_to_legacy_lz4_only_host() {
    use zuse_remote::session::{self, AttachReply, AttachRequest};
    let root = tempfile::tempdir().unwrap();
    let invitation = Invitation::generate().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let secret = invitation.clone();
    let peer = tokio::spawn(async move {
        use futures::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        let Message::Binary(first) = socket.next().await.unwrap().unwrap() else {
            panic!("handshake")
        };
        let (mut channel, reply) = zuse_remote::accept(&secret.id, &secret.secret, &first).unwrap();
        socket.send(Message::Binary(reply)).await.unwrap();
        while let Some(Ok(Message::Binary(record))) = socket.next().await {
            let Some(bytes) = channel.open(&record).unwrap() else {
                continue;
            };
            let reply = if let Some(reply) = zuse_remote::heartbeat::response(&bytes).unwrap() {
                reply
            } else {
                let decoded = session::decode_message(bytes).unwrap();
                let frame: zuse_rpc::ClientFrame = serde_json::from_slice(&decoded).unwrap();
                let out = match frame.method.as_deref() {
                    Some(session::ATTACH_METHOD) => {
                        let req: AttachRequest = serde_json::from_value(frame.params).unwrap();
                        assert!(req.caps.iter().any(|c| c == session::CAP_LZ4));
                        serde_json::to_vec(&json!({
                            "id": frame.id,
                            "ok": AttachReply {
                                session: "lz4-only".into(),
                                resumed: false,
                                received: 0,
                                caps: vec![session::CAP_LZ4.into()],
                                engine_info: None,
                                routes: vec![],
                            }
                        }))
                        .unwrap()
                    }
                    Some("Echo") => {
                        let raw = serde_json::to_vec(&json!({"id": frame.id, "ok": frame.params}))
                            .unwrap();
                        session::encode_message(&raw, true)
                    }
                    other => serde_json::to_vec(
                        &json!({"id": frame.id, "err": format!("unexpected: {other:?}")}),
                    )
                    .unwrap(),
                };
                out
            };
            for record in channel.seal(&reply).unwrap() {
                socket.send(Message::Binary(record)).await.unwrap();
            }
        }
    });
    let paired = PairedHost::new(
        &PairedTarget::for_route(&origin, invitation).unwrap(),
        Some(root.path()),
    );
    let status = paired.status();
    let channel = within(paired.connect(CancellationToken::new()))
        .await
        .unwrap();
    assert!(status.borrow().as_ref().unwrap().compressed);
    let payload = json!({"chatId": "c1", "text": "a".repeat(300)});
    assert_eq!(
        within(client(channel).call("Echo", payload.clone()))
            .await
            .unwrap(),
        payload
    );
    peer.abort();
}
