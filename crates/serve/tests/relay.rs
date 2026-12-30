//! The real broker routes opaque records between outbound hosts and native RPC.
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio_tungstenite::{
    connect_async,
    tungstenite::{Message, client::IntoClientRequest},
};
use tokio_util::sync::CancellationToken;
use zuse_remote::{Invitation, PairedTarget, authority::Authority};
use zuse_rpc::{RpcError, RpcReply, RpcService};
use zuse_serve::{
    BrowserServer,
    relay::{Admission, HostStatus, HostToken, Login, Operator, RelayBroker, serve_host},
};
struct Echo(Arc<AtomicUsize>, Arc<AtomicUsize>);
struct Subscription(Arc<AtomicUsize>);
impl Drop for Subscription {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}
#[async_trait::async_trait]
impl RpcService for Echo {
    async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        if method == "Watch" {
            self.1.fetch_add(1, Ordering::SeqCst);
            let guard = Subscription(self.1.clone());
            let tail = futures::stream::once(async move {
                let _guard = guard;
                futures::future::pending::<Value>().await
            });
            return Ok(RpcReply::Stream(Box::pin(
                futures::stream::once(async { json!({"ready":true}) }).chain(tail),
            )));
        }
        RpcReply::value(&params)
    }
}
struct Fixture {
    root: tempfile::TempDir,
    authority: Authority,
    invitation: Invitation,
    origin: String,
    token: String,
    calls: Arc<AtomicUsize>,
    subscriptions: Arc<AtomicUsize>,
    stop: CancellationToken,
    broker: tokio::task::JoinHandle<anyhow::Result<()>>,
    host: tokio::task::JoinHandle<anyhow::Result<()>>,
}
impl Fixture {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let authority = Authority::open(root.path()).unwrap();
        let (_, invitation) = authority.create("Relay client").unwrap();
        let secret = BrowserServer::random_token();
        let token = HostToken::parse(secret.clone()).unwrap();
        let stop = CancellationToken::new();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let broker = tokio::spawn(
            RelayBroker::for_operator(token.clone()).serve_with_shutdown(
                listener,
                root.path().into(),
                None,
                stop.clone().cancelled_owned(),
            ),
        );
        let calls = Arc::new(AtomicUsize::new(0));
        let subscriptions = Arc::new(AtomicUsize::new(0));
        let server = BrowserServer::new(
            Arc::new(Echo(calls.clone(), subscriptions.clone())),
            BrowserServer::random_token(),
            None,
        )
        .unwrap()
        .with_pairings(authority.clone(), "host-device")
        .with_shutdown_token(stop.clone());
        let login = Arc::new(Operator {
            origin: origin.clone(),
            token: token.clone(),
        });
        let host = tokio::spawn(serve_host(
            server,
            login,
            tokio::sync::watch::channel(None).1,
            HostStatus::default(),
        ));
        Self {
            root,
            authority,
            invitation,
            origin,
            token: secret,
            calls,
            subscriptions,
            stop,
            broker,
            host,
        }
    }
    fn target(&self) -> PairedTarget {
        PairedTarget::new(&self.origin, self.invitation.clone()).unwrap()
    }
    async fn client(&self) -> zuse_rpc::RpcClient {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                match zuse_rpc::connect_paired(&self.target()).await {
                    Ok(client) => return client,
                    Err(_) => tokio::time::sleep(Duration::from_millis(30)).await,
                }
            }
        })
        .await
        .unwrap()
    }
    async fn close(self) {
        self.stop.cancel();
        tokio::time::timeout(Duration::from_secs(3), self.host)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        tokio::time::timeout(Duration::from_secs(3), self.broker)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
    }
}
#[tokio::test]
async fn broker_rejects_unregistered_hosts_plaintext_and_wrong_pairing_keys() {
    let fixture = Fixture::new().await;
    let mut request = format!(
        "{}/api/paired-host/{}",
        fixture.origin.replace("http:", "ws:"),
        fixture.invitation.id.as_str()
    )
    .into_client_request()
    .unwrap();
    request
        .headers_mut()
        .insert("authorization", "Bearer invalid".parse().unwrap());
    assert!(
        matches!(connect_async(request).await,Err(tokio_tungstenite::tungstenite::Error::Http(response))if response.status()==401)
    );
    let client = fixture.client().await;
    assert_eq!(client.call("Echo", json!({})).await.unwrap(), json!({}));
    drop(client);
    let mut wrong = Invitation::generate().unwrap();
    wrong.id = fixture.invitation.id.clone();
    let target = PairedTarget::new(&fixture.origin, wrong).unwrap();
    assert!(zuse_rpc::connect_paired(&target).await.is_err());
    let (mut socket, _) = connect_async(fixture.target().socket_url()).await.unwrap();
    socket
        .send(Message::Text("{\"id\":1,\"method\":\"Echo\"}".into()))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while let Some(frame) = socket.next().await {
            if frame.is_err() || matches!(frame, Ok(Message::Close(_))) {
                return;
            }
            assert!(!matches!(
                frame,
                Ok(Message::Text(_)) | Ok(Message::Binary(_))
            ));
        }
    })
    .await
    .unwrap();
    assert_eq!(fixture.calls.load(Ordering::SeqCst), 1);
    fixture.close().await;
}

/// A relay whose accounts are named by their credential.
struct Relay {
    origin: String,
    stop: CancellationToken,
    _assets: tempfile::TempDir,
}
impl Relay {
    async fn new(daily: u64) -> Self {
        let assets = tempfile::tempdir().unwrap();
        let stop = CancellationToken::new();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let admit = Arc::new(|name: &str| Some(name.to_owned()));
        tokio::spawn(RelayBroker::new(admit, Some(daily)).serve_with_shutdown(
            listener,
            assets.path().into(),
            None,
            stop.clone().cancelled_owned(),
        ));
        Self {
            origin,
            stop,
            _assets: assets,
        }
    }
    /// A computer of `account` that answers for the pairings of `authority`.
    fn computer(&self, account: &str, authority: &Authority) -> HostStatus {
        let status = HostStatus::default();
        let echo = Echo(Arc::default(), Arc::default());
        let server = BrowserServer::new(Arc::new(echo), BrowserServer::random_token(), None)
            .unwrap()
            .with_pairings(authority.clone(), "computer")
            .with_shutdown_token(self.stop.child_token());
        let login = Arc::new(Named(Admission {
            origin: self.origin.clone(),
            bearer: account.into(),
        }));
        tokio::spawn(serve_host(
            server,
            login,
            tokio::sync::watch::channel(None).1,
            status.clone(),
        ));
        status
    }
    async fn device(&self, invitation: &Invitation) -> Option<zuse_rpc::RpcClient> {
        let target = PairedTarget::new(&self.origin, invitation.clone()).unwrap();
        zuse_rpc::connect_paired(&target).await.ok()
    }
}
struct Named(Admission);
#[async_trait::async_trait]
impl Login for Named {
    async fn login(&self) -> Result<Admission, zuse_protocol::phone_relay::Problem> {
        Ok(self.0.clone())
    }
}
async fn soon<T>(mut check: impl AsyncFnMut() -> Option<T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(found) = check().await {
                return found;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    })
    .await
    .expect("nothing in time")
}

#[tokio::test]
async fn a_computer_connects_once_it_has_a_pairing_and_keeps_one_connection() {
    let relay = Relay::new(u64::MAX).await;
    let root = tempfile::tempdir().unwrap();
    let authority = Authority::open(root.path()).unwrap();
    let status = relay.computer("one", &authority);
    // The address is known for an invitation, and nobody is waited for.
    soon(async || status.report().origin).await;
    assert!(!status.report().connected);
    let (_, invitation) = authority.create("Phone").unwrap();
    let phone = soon(async || relay.device(&invitation).await).await;
    assert_eq!(
        phone.call("Echo", json!({"a":1})).await.unwrap(),
        json!({"a":1})
    );
    let report = status.report();
    assert!(report.connected && report.sessions == 1, "{report:?}");
    drop(phone);
    soon(async || (status.report().sessions == 0).then_some(())).await;
    assert!(status.report().connected);
    relay.stop.cancel();
}

#[tokio::test]
async fn an_account_that_used_up_its_day_is_told_so_and_others_go_on() {
    let relay = Relay::new(200_000).await;
    let roots = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
    let [one, two] = roots
        .each_ref()
        .map(|root| Authority::open(root.path()).unwrap());
    let (_, first) = one.create("Phone").unwrap();
    let (_, second) = two.create("Phone").unwrap();
    let status = relay.computer("one", &one);
    relay.computer("two", &two);
    let phone = soon(async || relay.device(&first).await).await;
    let large = json!({"text": "x".repeat(150_000)});
    let lost = tokio::time::timeout(Duration::from_secs(5), phone.call("Echo", large)).await;
    assert!(!matches!(lost, Ok(Ok(_))), "went through past the limit");
    soon(async || status.report().paused_until).await;
    assert!(relay.device(&first).await.is_none());
    let other = soon(async || relay.device(&second).await).await;
    assert_eq!(other.call("Echo", json!({})).await.unwrap(), json!({}));
    relay.stop.cancel();
}

#[tokio::test]
async fn nobody_takes_over_a_pairing_of_another_account() {
    let relay = Relay::new(u64::MAX).await;
    let root = tempfile::tempdir().unwrap();
    let authority = Authority::open(root.path()).unwrap();
    let (_, invitation) = authority.create("Phone").unwrap();
    relay.computer("one", &authority);
    drop(soon(async || relay.device(&invitation).await).await);
    let mut request = format!("{}/api/relay/host", relay.origin.replace("http:", "ws:"))
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("authorization", "Bearer other".parse().unwrap());
    let (mut other, _) = connect_async(request).await.unwrap();
    let claim = json!({"type":"pairs","ids":[invitation.id.as_str()]});
    other.send(Message::Text(claim.to_string())).await.unwrap();
    // Answered after the claim was read.
    other.send(Message::Ping(vec![1])).await.unwrap();
    while !matches!(other.next().await.unwrap().unwrap(), Message::Pong(_)) {}
    let phone = relay
        .device(&invitation)
        .await
        .expect("still the first computer's");
    assert_eq!(phone.call("Echo", json!({})).await.unwrap(), json!({}));
    relay.stop.cancel();
}

/// What Zuse up to 0.30 does: a waiting connection per pairing.
#[tokio::test]
async fn a_computer_from_before_still_answers_for_its_pairings() {
    let fixture = Fixture::new().await;
    let pair = zuse_remote::PairId::generate().unwrap();
    let address = fixture.origin.replace("http:", "ws:");
    let mut request = format!("{address}/api/paired-host/{}", pair.as_str())
        .into_client_request()
        .unwrap();
    request.headers_mut().insert(
        "authorization",
        format!("Bearer {}", fixture.token).parse().unwrap(),
    );
    let (mut computer, _) = connect_async(request).await.unwrap();
    let (mut phone, _) = connect_async(format!("{address}/api/paired-rpc/{}", pair.as_str()))
        .await
        .unwrap();
    phone.send(Message::Binary(vec![1, 2, 3])).await.unwrap();
    let mut heard = Vec::new();
    while heard.len() < 2 {
        match computer.next().await.unwrap().unwrap() {
            Message::Ping(_) => {}
            other => heard.push(other),
        }
    }
    assert_eq!(
        heard,
        [
            Message::Text("connected".into()),
            Message::Binary(vec![1, 2, 3])
        ]
    );
    computer.send(Message::Binary(vec![4])).await.unwrap();
    assert_eq!(
        phone.next().await.unwrap().unwrap(),
        Message::Binary(vec![4])
    );
    fixture.close().await;
}

/// Answers like a computer whose owner allowed one app.
struct AppHost;
#[async_trait::async_trait]
impl RpcService for AppHost {
    async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
        match method {
            "ExternalMcpRequest" if params["token"] == "a".repeat(64) => RpcReply::value(
                &json!({"at":params["resource"],"echo":"x".repeat(200_000),"request":params["request"]}),
            ),
            "ExternalMcpRequest" => Err(RpcError::Capability("mcp.invalid_token".into())),
            _ => RpcReply::value(&json!({"method":method})),
        }
    }
}
#[tokio::test]
async fn an_app_reaches_the_mcp_server_and_nothing_else_on_the_computer() {
    let relay = Relay::new(1 << 30).await;
    let root = tempfile::tempdir().unwrap();
    let authority = Authority::open(root.path()).unwrap();
    let open = |account: &str, seed: &str| {
        let server = BrowserServer::new(Arc::new(AppHost), BrowserServer::random_token(), None)
            .unwrap()
            .with_pairings(authority.clone(), "host-device")
            .with_shutdown_token(relay.stop.clone());
        let login = Arc::new(Named(Admission {
            origin: relay.origin.clone(),
            bearer: account.into(),
        }));
        let (seeds, apps) = tokio::sync::watch::channel(Some(seed.to_owned()));
        let status = HostStatus::default();
        tokio::spawn(serve_host(server, login, apps, status.clone()));
        (seeds, status)
    };
    let seed = "5".repeat(32);
    // No paired device is needed.
    let (seeds, status) = open("one", &seed);
    let address = soon(async || status.report().apps).await;
    // Another account that learned the seed still gets an address of its own.
    let (_other, other) = open("two", &seed);
    assert_ne!(soon(async || other.report().apps).await, address);

    let http = reqwest::Client::new();
    let ask = |token: String, body: Value| {
        let request = http.post(format!("{address}/mcp")).bearer_auth(token);
        request.json(&body).send()
    };
    let ping = json!({"jsonrpc":"2.0","id":1,"method":"ping","params":{"long":"y".repeat(90_000)}});
    let reply = ask("a".repeat(64), ping.clone()).await.unwrap();
    assert_eq!(reply.status(), 200);
    assert_eq!(reply.headers()["content-type"], "application/json");
    let reply: Value = reply.json().await.unwrap();
    assert_eq!(reply["at"], format!("{address}/mcp"));
    assert_eq!(reply["request"], ping);
    assert_eq!(reply["echo"].as_str().unwrap().len(), 200_000);

    // Nothing of a reply is lost when many come and go.
    for _ in 0..40 {
        assert_eq!(
            ask(
                "a".repeat(64),
                json!({"jsonrpc":"2.0","id":2,"method":"ping"})
            )
            .await
            .unwrap()
            .status(),
            200
        );
    }

    // A stranger is told where to sign in, at the relay's address.
    let refused = ask("b".repeat(64), ping).await.unwrap();
    assert_eq!(refused.status(), 401);
    let metadata = format!("{address}/.well-known/oauth-protected-resource/mcp");
    let header = refused.headers()["www-authenticate"].to_str().unwrap();
    assert!(header.contains(&metadata), "{header}");
    let metadata: Value = http
        .get(metadata)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(metadata["authorization_servers"], json!([address]));
    let at_root = address.replace("/apps/", "/.well-known/oauth-authorization-server/apps/");
    let server: Value = http
        .get(at_root)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(server["issuer"], address);

    // The owner's pages stay on the computer.
    for path in [
        "/mcp/connect",
        "/mcp/sign-in.js",
        "/api/session",
        "/api/rpc",
    ] {
        let reply = http.get(format!("{address}{path}")).send().await.unwrap();
        let text = reply.text().await.unwrap();
        assert!(!text.contains("Connected apps"), "{path}: {text}");
    }
    seeds.send_replace(None);
    soon(async || status.report().apps.is_none().then_some(())).await;
    let gone = http.post(format!("{address}/mcp")).json(&json!({})).send();
    assert_eq!(gone.await.unwrap().status(), 503);
    relay.stop.cancel();
}
