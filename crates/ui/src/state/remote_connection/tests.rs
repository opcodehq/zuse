use super::*;
use futures::{StreamExt, stream};
use serde_json::{Value, json};
use std::{
    sync::{
        RwLock,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use zuse_rpc::{RpcReply, RpcService};
struct Service {
    info: RwLock<EngineInfo>,
    writes: AtomicUsize,
    watches: AtomicUsize,
}
#[async_trait]
impl RpcService for Service {
    async fn handle(&self, method: &str, _: Value) -> Result<RpcReply, RpcError> {
        match method {
            methods::ENGINE_INFO => RpcReply::value(&*self.info.read().unwrap()),
            "Write" => {
                self.writes.fetch_add(1, Ordering::SeqCst);
                futures::future::pending().await
            }
            "Read" => RpcReply::value(&"fresh"),
            "Watch" => {
                let n = self.watches.fetch_add(1, Ordering::SeqCst) + 1;
                Ok(RpcReply::Stream(Box::pin(
                    stream::once(async move { json!(n) }).chain(stream::pending()),
                )))
            }
            _ => Err(RpcError::UnknownMethod(method.into())),
        }
    }
}
async fn bounded<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(5), future)
        .await
        .expect("Paired recovery deadline")
}
fn serve(
    listener: tokio::net::TcpListener,
    service: Arc<Service>,
    authority: zuse_remote::authority::Authority,
    root: &std::path::Path,
) -> (
    CancellationToken,
    tokio::task::JoinHandle<anyhow::Result<()>>,
) {
    let server = zuse_serve::BrowserServer::new(service, "x".repeat(64), None)
        .unwrap()
        .with_pairings(authority, "paired-host");
    let stop = CancellationToken::new();
    let task = tokio::spawn(server.serve_with_shutdown(
        listener,
        root.into(),
        None,
        stop.clone().cancelled_owned(),
    ));
    (stop, task)
}
#[tokio::test]
async fn native_paired_reconnect_uses_fresh_encryption_without_replaying_a_write() {
    let root = tempfile::tempdir().unwrap();
    let authority = zuse_remote::authority::Authority::open(root.path()).unwrap();
    let (_, invitation) = authority.create("Recovery client").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let target = zuse_remote::PairedTarget::new(&format!("http://{address}"), invitation).unwrap();
    let service = Arc::new(Service {
        info: RwLock::new(EngineInfo {
            profile_id: None,
            device_id: "paired-host".into(),
            device_name: None,
            workspace_scope: WorkspaceScope::Local,
            cursor_sdk_version: None,
            capabilities: vec![],
        }),
        writes: AtomicUsize::new(0),
        watches: AtomicUsize::new(0),
    });
    let (stop, task) = serve(listener, service.clone(), authority.clone(), root.path());
    let engine = bounded(paired(target.clone(), &std::env::temp_dir()))
        .await
        .unwrap();
    let mut status = engine.inner.remote_status().unwrap();
    let mut watch = engine
        .client()
        .subscribe_scoped("Watch", json!({}))
        .await
        .unwrap();
    assert_eq!(bounded(watch.recv()).await.unwrap(), 1);
    let sender = engine.clone();
    let write = tokio::spawn(async move { sender.client().call("Write", json!({})).await });
    bounded(async {
        while service.writes.load(Ordering::SeqCst) != 1 {
            tokio::task::yield_now().await;
        }
    })
    .await;
    stop.cancel();
    bounded(task).await.unwrap().unwrap();
    assert!(
        bounded(write)
            .await
            .unwrap()
            .unwrap_err()
            .to_string()
            .contains("may have completed")
    );
    assert!(bounded(watch.recv()).await.is_none());
    assert!(
        engine
            .client()
            .call("Write", json!({}))
            .await
            .unwrap_err()
            .to_string()
            .contains("not sent")
    );
    let listener = tokio::net::TcpListener::bind(address).await.unwrap();
    let (stop, task) = serve(listener, service.clone(), authority.clone(), root.path());
    bounded(async {
        loop {
            if !engine.same_connection(&engine.current_connection())
                && *status.borrow_and_update() == Status::Ready
            {
                break;
            }
            status.changed().await.unwrap();
        }
    })
    .await;
    assert_eq!(
        bounded(engine.client().call("Read", json!({})))
            .await
            .unwrap(),
        "fresh"
    );
    let mut watch = engine
        .client()
        .subscribe_scoped("Watch", json!({}))
        .await
        .unwrap();
    assert_eq!(bounded(watch.recv()).await.unwrap(), 2);
    let media = bounded(engine.media_client()).await.unwrap();
    assert_eq!(
        bounded(media.call("Read", json!({}))).await.unwrap(),
        "fresh"
    );
    // Detaching this viewport also retires its auxiliary socket, without stopping
    // the host or invalidating a different client's saved authorization.
    engine.shutdown().await;
    assert!(bounded(watch.recv()).await.is_none());
    assert!(bounded(media.call("Read", json!({}))).await.is_err());
    let independent = bounded(zuse_rpc::connect_paired(&target)).await.unwrap();
    assert_eq!(
        bounded(independent.call("Read", json!({}))).await.unwrap(),
        "fresh"
    );
    drop(independent);
    let engine = bounded(paired(target, &std::env::temp_dir()))
        .await
        .unwrap();
    let mut status = engine.inner.remote_status().unwrap();
    // The computer updates: it comes back with other versions and features,
    // and its open chats go on.
    {
        let mut info = service.info.write().unwrap();
        info.cursor_sdk_version = Some("updated".into());
        info.device_name = Some("renamed".into());
        info.capabilities = vec!["new-feature".into()];
    }
    stop.cancel();
    bounded(task).await.unwrap().unwrap();
    let listener = tokio::net::TcpListener::bind(address).await.unwrap();
    let (stop, task) = serve(listener, service.clone(), authority.clone(), root.path());
    bounded(async {
        loop {
            if !engine.same_connection(&engine.current_connection())
                && *status.borrow_and_update() == Status::Ready
            {
                break;
            }
            status.changed().await.unwrap();
        }
    })
    .await;
    assert!(
        engine
            .current_connection()
            .engine_info()
            .supports("new-feature")
    );
    assert_eq!(
        bounded(engine.client().call("Read", json!({})))
            .await
            .unwrap(),
        "fresh"
    );
    assert!(bounded(engine.media_client()).await.is_ok());
    // Another profile answers there: nothing goes to it.
    service.info.write().unwrap().profile_id = Some("another-profile".into());
    stop.cancel();
    bounded(task).await.unwrap().unwrap();
    let listener = tokio::net::TcpListener::bind(address).await.unwrap();
    let (stop, task) = serve(listener, service.clone(), authority, root.path());
    bounded(async {
        loop {
            if matches!(&*status.borrow_and_update(), Status::Blocked(_)) {
                break;
            }
            status.changed().await.unwrap();
        }
    })
    .await;
    assert!(!engine.retry_connection());
    assert!(bounded(engine.media_client()).await.is_err());
    assert_eq!(service.writes.load(Ordering::SeqCst), 1);
    stop.cancel();
    bounded(task).await.unwrap().unwrap();
}

#[tokio::test]
async fn reattaching_paired_link_surfaces_reconnecting_after_grace_and_returns_ready() {
    use zuse_remote::{Route, RouteKind};
    use zuse_rpc::paired_link::{LinkState, LinkStatus};

    struct FakeLinkSource {
        link: tokio::sync::watch::Sender<Option<LinkStatus>>,
        retries: AtomicUsize,
        closed: CancellationToken,
        _replies: tokio::sync::Mutex<Vec<tokio::sync::mpsc::Sender<String>>>,
        _requests: tokio::sync::Mutex<Vec<tokio::sync::mpsc::Receiver<String>>>,
    }

    #[async_trait]
    impl Source for FakeLinkSource {
        fn cancellation(&self) -> CancellationToken {
            self.closed.clone()
        }
        fn closed_message(&self) -> &'static str {
            "ended"
        }
        fn retry(&self, _failed: bool) {
            self.retries.fetch_add(1, Ordering::SeqCst);
        }
        fn link_status(&self) -> Option<LinkWatch> {
            Some(self.link.subscribe())
        }
        async fn connect(
            self: Arc<Self>,
        ) -> Result<(zuse_rpc::reconnect::Channel, String), RpcError> {
            let (outgoing, requests) = tokio::sync::mpsc::channel(16);
            let (reply, incoming) = tokio::sync::mpsc::channel(16);
            self._requests.lock().await.push(requests);
            self._replies.lock().await.push(reply);
            let info = EngineInfo {
                device_id: "paired-host".into(),
                device_name: None,
                workspace_scope: WorkspaceScope::Local,
                cursor_sdk_version: None,
                capabilities: vec![],
                profile_id: None,
            };
            Ok((
                zuse_rpc::reconnect::Channel {
                    outgoing,
                    incoming,
                    closed: CancellationToken::new(),
                    engine_info: Some(serde_json::to_value(info).unwrap()),
                },
                "http://100.96.243.59:27657".into(),
            ))
        }
    }

    let route = Route {
        kind: RouteKind::Tailnet,
        origin: "http://100.96.243.59:27657".into(),
    };
    let status_for = |state| {
        Some(LinkStatus {
            state,
            route: route.clone(),
            rtt_ms: Some(12),
            resumable: true,
            compressed: true,
        })
    };
    let (link, _) = tokio::sync::watch::channel(status_for(LinkState::Connected));
    let source = Arc::new(FakeLinkSource {
        link: link.clone(),
        retries: AtomicUsize::new(0),
        closed: CancellationToken::new(),
        _replies: tokio::sync::Mutex::new(Vec::new()),
        _requests: tokio::sync::Mutex::new(Vec::new()),
    });
    let engine = bootstrap_with_reattach_grace(
        source.clone(),
        Some("paired-host"),
        Duration::from_millis(60),
    )
    .await
    .unwrap();
    let initial_connection = engine.current_connection();
    let mut status = engine.inner.remote_status().unwrap();
    assert_eq!(*status.borrow_and_update(), Status::Ready);

    // A short blip recovers before grace expires without flipping the UI offline.
    link.send_replace(status_for(LinkState::Reattaching));
    tokio::time::sleep(Duration::from_millis(15)).await;
    link.send_replace(status_for(LinkState::Connected));
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(*status.borrow_and_update(), Status::Ready);

    // A sustained reattach surfaces Status::Reconnecting so the UI stops
    // hanging sends/loaders, and Retry reaches the link source.
    link.send_replace(status_for(LinkState::Reattaching));
    bounded(async {
        loop {
            if *status.borrow_and_update() == Status::Reconnecting {
                break;
            }
            status.changed().await.unwrap();
        }
    })
    .await;
    assert!(engine.retry_connection());
    assert_eq!(source.retries.load(Ordering::SeqCst), 1);

    // When reattach succeeds, the same lease returns to Ready without
    // bumping connection_revision (so live watches don't rebuild needlessly).
    link.send_replace(status_for(LinkState::Connected));
    bounded(async {
        loop {
            if *status.borrow_and_update() == Status::Ready {
                break;
            }
            status.changed().await.unwrap();
        }
    })
    .await;
    assert!(engine.same_connection(&initial_connection));
    engine.shutdown().await;
}

/// Another computer's dev server, opened here over the same encrypted
/// connection its chats use.
#[tokio::test]
async fn a_paired_computers_port_opens_here_and_survives_a_reconnect() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    struct Ports(EngineInfo, zuse_preview::tunnel::Tunnels);
    #[async_trait]
    impl RpcService for Ports {
        async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
            match method {
                methods::ENGINE_INFO => RpcReply::value(&self.0),
                methods::OPEN_PORT_TUNNEL => self.1.open(zuse_rpc::parse_params(params)?).await,
                methods::WRITE_PORT_TUNNEL => {
                    self.1.write(zuse_rpc::parse_params(params)?).await?;
                    RpcReply::value(&true)
                }
                _ => Err(RpcError::UnknownMethod(method.into())),
            }
        }
    }
    let service = Arc::new(Ports(
        EngineInfo {
            profile_id: None,
            device_id: "paired-host".into(),
            device_name: None,
            workspace_scope: WorkspaceScope::Local,
            cursor_sdk_version: None,
            capabilities: vec![],
        },
        Default::default(),
    ));
    let root = tempfile::tempdir().unwrap();
    let authority = zuse_remote::authority::Authority::open(root.path()).unwrap();
    let (_, invitation) = authority.create("Viewer").unwrap();
    let host = |listener| {
        let stop = CancellationToken::new();
        let server = zuse_serve::BrowserServer::new(service.clone(), "x".repeat(64), None)
            .unwrap()
            .with_pairings(authority.clone(), "paired-host");
        let task = tokio::spawn(server.serve_with_shutdown(
            listener,
            root.path().into(),
            None,
            stop.clone().cancelled_owned(),
        ));
        (stop, task)
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let target = zuse_remote::PairedTarget::new(&format!("http://{address}"), invitation).unwrap();
    let (stop, task) = host(listener);
    let engine = bounded(paired(target, &std::env::temp_dir()))
        .await
        .unwrap();
    assert!(crate::port_forward::applies(&engine));

    let page = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = page.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = page.accept().await {
            let mut request = [0; 4];
            // A check whether the port is in use connects and sends nothing.
            if socket.read_exact(&mut request).await.is_err() {
                continue;
            }
            let _ = socket.write_all(&[b"page:", &request[..]].concat()).await;
        }
    });
    let link = crate::port_forward::Link::new(engine.clone().into());
    // Both ends are this machine, which is exactly what the check is for.
    assert!(bounded(link.shares_loopback()).await.unwrap());
    let forward = bounded(link.forward(port)).await.unwrap();
    let visit = || async {
        let mut browser =
            tokio::net::TcpStream::connect(("127.0.0.1", forward.local_port())).await?;
        browser.write_all(b"GET ").await?;
        let mut reply = String::new();
        browser.read_to_string(&mut reply).await?;
        Ok::<_, std::io::Error>(reply)
    };
    assert_eq!(bounded(visit()).await.unwrap(), "page:GET ");

    stop.cancel();
    bounded(task).await.unwrap().unwrap();
    let (stop, task) = host(tokio::net::TcpListener::bind(address).await.unwrap());
    bounded(async {
        while visit().await.ok().as_deref() != Some("page:GET ") {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    engine.shutdown().await;
    stop.cancel();
    bounded(task).await.unwrap().unwrap();
}
