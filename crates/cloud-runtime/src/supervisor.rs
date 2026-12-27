//! One gateway/renewal supervisor. Engine ownership stays with the executable.
use crate::{Authority, Identity, authority::Failure, now_ms};
use anyhow::{Result, bail};
use std::{sync::Arc, time::Duration};
use tokio_util::{sync::CancellationToken, task::AbortOnDropHandle};

/// What a gateway client may call on this computer's engine. Several members
/// share a team computer's engine, so work a member starts there always goes
/// through server admission, whatever the computer's command delivery mode:
/// the server records who sent it and checks their access per command. A
/// member's direct connection reads, watches and answers like the owner's
/// does on a personal computer; it never runs work around that lane.
pub(crate) fn gateway_service(
    service: &Arc<dyn zuse_rpc::RpcService>,
    owner: &str,
) -> Arc<dyn zuse_rpc::RpcService> {
    if owner.starts_with("organization:") {
        crate::rpc_guard::CanonicalTaskRpc::new(service.clone())
    } else {
        service.clone()
    }
}

/// A live gateway socket, with what it was dialled with.
///
/// Startup serves the gateway twice: once while the computer prepares (so a
/// fast-start first turn can run) and again once it is enrolled. The first
/// supervisor parks its socket and the second one carries it on, so enrolling
/// never closes a socket that works: a first turn's model stream relayed over
/// it survives (INF-12, 2026-12-21).
pub struct Link {
    socket: AbortOnDropHandle<Result<(), zuse_rpc::RpcError>>,
    /// Closes this socket only. Not a child of any serve cycle, so ending a
    /// cycle never closes a parked socket.
    close: CancellationToken,
    /// Pending until the socket upgrade finishes.
    connection: Option<tokio::sync::oneshot::Receiver<()>>,
    attached: bool,
    bootstrap: zuse_protocol::cloud::CloudRuntimeBootstrap,
    started: std::time::Instant,
}
impl Link {
    fn dial(
        grant: zuse_rpc::cloud::Grant,
        service: Arc<dyn zuse_rpc::RpcService>,
        bootstrap: zuse_protocol::cloud::CloudRuntimeBootstrap,
    ) -> Self {
        let close = CancellationToken::new();
        let (connected, connection) = tokio::sync::oneshot::channel();
        let socket = AbortOnDropHandle::new(tokio::spawn({
            let workspace = bootstrap.workspace_id.clone();
            let owner = bootstrap.zuse_account_id.clone();
            let token = close.clone();
            async move {
                zuse_rpc::cloud::serve_guest_connected(
                    service,
                    grant,
                    &workspace,
                    &owner,
                    token,
                    Some(connected),
                )
                .await
            }
        }));
        Self {
            socket,
            close,
            connection: Some(connection),
            attached: false,
            bootstrap,
            started: std::time::Instant::now(),
        }
    }
    /// Close the socket gracefully (a WebSocket Close frame) and wait for it.
    async fn shut(mut self) {
        self.close.cancel();
        let _ = (&mut self.socket).await;
    }
}

/// Serve the workspace gateway until `cancel` (close the socket) or `park`
/// (stop supervising and return the live socket, for the next [`serve`] to
/// carry on). `carried` is a socket parked by an earlier supervisor: it is
/// used as is, without a new dial.
pub async fn serve(
    authority: &Authority,
    identity: &mut Identity,
    service: Arc<dyn zuse_rpc::RpcService>,
    cancel: CancellationToken,
    park: Option<CancellationToken>,
    credentials: tokio::sync::watch::Sender<zuse_protocol::cloud::CloudRuntimeBootstrap>,
    mut carried: Option<Link>,
) -> Result<Option<Link>> {
    // Milliseconds. A dropped gateway reconnects almost at once; repeated
    // failures back off to at most 5s, with jitter so a restarted API is not
    // hit by every runtime in the same instant.
    let mut backoff = RECONNECT_START_MS;
    let mut outage = Outage::default();
    let mut initial_connection = !identity.acknowledged()
        && identity.bootstrap().is_some_and(|boot| {
            boot.launch_intent.is_some()
                && boot.extra.get("bootstrapAckMode") == Some(&serde_json::json!("gateway-v1"))
        });
    let parked = || park.as_ref().is_some_and(CancellationToken::is_cancelled);
    let parking = async {
        match &park {
            Some(park) => park.cancelled().await,
            None => std::future::pending().await,
        }
    };
    tokio::pin!(parking);
    loop {
        if parked() {
            return Ok(carried.take());
        }
        if cancel.is_cancelled() {
            if let Some(link) = carried.take() {
                link.shut().await;
            }
            return Ok(None);
        }
        let bootstrap = identity
            .bootstrap()
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("runtime_not_enrolled"))?;
        if identity.has_pending_renewal()
            || bootstrap.runtime_credential_expires_at <= now_ms() + 60000
        {
            let renewed = authority.renew(identity).await;
            publish(identity, &credentials);
            match renewed {
                Ok(()) => {
                    outage.recovered(std::time::Instant::now());
                    backoff = backoff.min(RECONNECT_MAX_MS);
                }
                Err(error) if retryable(&error) => {
                    let cap = outage.failed(&error, std::time::Instant::now());
                    wait_ms(&cancel, jittered(backoff.min(cap))).await;
                    backoff = (backoff * 2).min(cap);
                    continue;
                }
                Err(error) => return Err(error),
            }
        }
        let mut link = match carried.take() {
            // The socket is already up: no lifecycle check, no new dial.
            Some(link) => link,
            None => {
                let bootstrap = identity
                    .bootstrap()
                    .cloned()
                    .ok_or_else(|| anyhow::anyhow!("runtime_not_enrolled"))?;
                // Archive can win before the first gateway attaches, or between reconnects.
                // A denied socket has no live lease for the authority to fence, so inspect
                // durable lifecycle intent before retrying the connection.
                if !std::mem::replace(&mut initial_connection, false) {
                    match authority
                        .lifecycle(
                            &bootstrap,
                            zuse_protocol::cloud_lifecycle::RuntimeRequest::Query,
                        )
                        .await
                    {
                        Ok(Some(d))
                            if matches!(
                                d.action,
                                zuse_protocol::cloud_lifecycle::Action::Pause
                                    | zuse_protocol::cloud_lifecycle::Action::Archive
                            ) && d.phase == "quiescing" =>
                        {
                            bail!("runtime_quiescence_requested")
                        }
                        Err(error) if retryable(&error) => {
                            let cap = outage.failed(&error, std::time::Instant::now());
                            wait_ms(&cancel, jittered(backoff.min(cap))).await;
                            backoff = (backoff * 2).min(cap);
                            continue;
                        }
                        Err(error) => return Err(error),
                        _ => {
                            outage.recovered(std::time::Instant::now());
                            backoff = backoff.min(RECONNECT_MAX_MS);
                        }
                    }
                }
                let mut grant = authority.gateway(&bootstrap)?;
                if identity.acknowledged() {
                    grant.storage_binding = None;
                }
                Link::dial(
                    grant,
                    gateway_service(&service, &bootstrap.zuse_account_id),
                    bootstrap,
                )
            }
        };
        let mut renewal = tokio::time::interval(Duration::from_secs(30));
        renewal.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            let connecting = async {
                match link.connection.as_mut() {
                    Some(connection) => connection.await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {biased;
                // Parking wins over a cycle ending at the same moment: the
                // caller hands the socket on rather than closing it.
                _=&mut parking=> return Ok(Some(link)),
                _=cancel.cancelled()=> {link.shut().await;return Ok(None);}
                result=connecting => {
                    link.connection = None;
                    link.attached = result.is_ok();
                    let bootstrap = &link.bootstrap;
                    tracing::info!(workspace=%bootstrap.workspace_id, phase="runtime-gateway-connect", duration_ms=link.started.elapsed().as_millis() as u64, succeeded=result.is_ok(), "Cloud startup phase");
                    if result.is_ok() && bootstrap.extra.get("startupBindingVersion") == Some(&serde_json::json!(2)) {
                        let mut committed = bootstrap.clone();
                        committed.extra.insert("startupBindingCommitted".into(), serde_json::json!(true));
                        credentials.send_replace(committed);
                    }
                    if result.is_ok() && bootstrap.extra.get("bootstrapAckMode") == Some(&serde_json::json!("gateway-v1")) && !identity.acknowledged() {
                        identity.acknowledge()?;
                    }
                }
                result=&mut link.socket=> {
                    // Say why an upgrade failed (a first one also leaves the
                    // startup binding uncommitted). Dial errors are static
                    // transport messages, never a credential.
                    if let (false, Ok(Err(error))) = (link.attached, &result) {
                        tracing::warn!(workspace=%link.bootstrap.workspace_id, %error, "Cloud gateway connection failed");
                    }
                    match result {
                        // A socket that still carried the credential this
                        // runtime has since renewed reconnects with the new
                        // one; only a fence of the current credential ends it.
                        Ok(Err(zuse_rpc::RpcError::Capability(code))) if code=="cloud.runtime_fenced" && !renewed_since(identity, &link.bootstrap)=>bail!("runtime_authority_fenced"),
                        Err(_)=>bail!("runtime_gateway_worker_failed"),
                        _=>{},
                    }
                    break;
                }
                _=renewal.tick()=> {
                    let boot=identity.bootstrap().ok_or_else(||anyhow::anyhow!("runtime_not_enrolled"))?;
                    if identity.has_pending_renewal() || boot.runtime_credential_expires_at<=now_ms()+120000 {
                        let renewed = authority.renew(identity).await;
                        publish(identity, &credentials);
                        match renewed {
                            Ok(())=>{backoff=RECONNECT_START_MS;outage.recovered(std::time::Instant::now());},Err(error) if retryable(&error)=>{outage.failed(&error, std::time::Instant::now());},Err(error)=>return Err(error),
                        }
                    }
                    if identity.bootstrap().is_none_or(|b|b.runtime_credential_expires_at<=now_ms()) {link.close.cancel();let _=(&mut link.socket).await;break;}
                }
            }
        }
        if link.started.elapsed() >= Duration::from_secs(30) {
            backoff = RECONNECT_START_MS;
        }
        drop(link);
        wait_ms(&cancel, jittered(backoff)).await;
        backoff = (backoff * 2).min(RECONNECT_MAX_MS);
    }
}
/// Hand consumers whatever credential the identity now holds, whether or not
/// the renewal call reported success: a failure after the identity changed
/// must not leave them presenting a bearer the identity no longer has.
fn publish(
    identity: &Identity,
    credentials: &tokio::sync::watch::Sender<zuse_protocol::cloud::CloudRuntimeBootstrap>,
) {
    if let Some(boot) = identity.bootstrap() {
        credentials.send_replace(boot.clone());
    }
}
/// Whether the identity holds a different credential than the one `used`
/// carried: a refusal of `used` then says nothing about the current one.
fn renewed_since(identity: &Identity, used: &zuse_protocol::cloud::CloudRuntimeBootstrap) -> bool {
    identity
        .bootstrap()
        .is_some_and(|current| current.runtime_credential != used.runtime_credential)
}
pub fn retryable(error: &anyhow::Error) -> bool {
    error.downcast_ref::<Failure>().is_some_and(|e| e.retryable)
}
const RECONNECT_START_MS: u64 = 200;
const RECONNECT_MAX_MS: u64 = 5_000;
/// Once the authority has refused (5xx/429) for this long without a single
/// success, back off further so a struggling or misconfigured API is not
/// hammered every 5 s by every computer, forever.
const SUSTAINED_OUTAGE: Duration = Duration::from_secs(5 * 60);
const SUSTAINED_MAX_MS: u64 = 60_000;
/// A refusal that lasts this long is reported once (WARN with its code and
/// count), instead of retrying silently.
const OUTAGE_REPORT_AFTER: Duration = Duration::from_secs(2 * 60);

/// Consecutive retryable authority refusals: bounded backoff and one report
/// per outage, so a permanent refusal answered with 503 is visible in the
/// guest log with its code, and recovery is logged with its duration.
#[derive(Default)]
struct Outage {
    since: Option<std::time::Instant>,
    failures: u32,
    code: &'static str,
    reported: bool,
}
impl Outage {
    /// Record a retryable failure; returns the backoff cap to use now.
    fn failed(&mut self, error: &anyhow::Error, now: std::time::Instant) -> u64 {
        let since = *self.since.get_or_insert(now);
        self.failures = self.failures.saturating_add(1);
        self.code = error
            .downcast_ref::<Failure>()
            .map(|f| f.code)
            .unwrap_or("runtime_authority_unavailable");
        let lasted = now.saturating_duration_since(since);
        if !self.reported && lasted >= OUTAGE_REPORT_AFTER {
            self.reported = true;
            tracing::warn!(
                code = self.code,
                failures = self.failures,
                seconds = lasted.as_secs(),
                "Cloud authority keeps refusing this runtime; still retrying with backoff"
            );
        }
        if lasted >= SUSTAINED_OUTAGE {
            SUSTAINED_MAX_MS
        } else {
            RECONNECT_MAX_MS
        }
    }
    fn recovered(&mut self, now: std::time::Instant) {
        if let Some(since) = self.since.take() {
            if self.reported {
                tracing::info!(
                    code = self.code,
                    failures = self.failures,
                    seconds = now.saturating_duration_since(since).as_secs(),
                    "Cloud authority answered again after a sustained refusal"
                );
            }
        }
        *self = Self::default();
    }
}
/// 75%..125% of `ms`, from the clock's sub-second noise (no RNG needed).
fn jittered(ms: u64) -> u64 {
    let noise = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64)
        .unwrap_or(0);
    ms * 3 / 4 + noise % (ms / 2 + 1)
}
async fn wait_ms(cancel: &CancellationToken, ms: u64) {
    tokio::select! {_=cancel.cancelled()=>{},_=tokio::time::sleep(Duration::from_millis(ms.min(SUSTAINED_MAX_MS * 5 / 4 + 1)))=>{}}
}
pub async fn wait(cancel: &CancellationToken, seconds: u64) {
    tokio::select! {_=cancel.cancelled()=>{},_=tokio::time::sleep(Duration::from_secs(seconds.min(10)))=>{}}
}

#[cfg(test)]
mod gateway_service_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use zuse_rpc::{RpcError, RpcReply, methods};
    struct Recorder(Arc<AtomicUsize>);
    #[async_trait::async_trait]
    impl zuse_rpc::RpcService for Recorder {
        async fn handle(
            &self,
            _: &str,
            _: serde_json::Value,
        ) -> std::result::Result<RpcReply, RpcError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            RpcReply::value(&serde_json::json!({"ok": true}))
        }
    }
    /// INVARIANT (2026-12-21): a team computer serves its members directly,
    /// but a member's work never bypasses server admission, which records
    /// the member and checks their access per command. Without this, a
    /// team computer in the older delivery mode would run a message sent
    /// over a member's direct connection with no sender and no access check.
    #[tokio::test]
    async fn a_team_computer_serves_members_reads_but_admits_their_work_through_the_server() {
        let calls = Arc::new(AtomicUsize::new(0));
        let engine: Arc<dyn zuse_rpc::RpcService> = Arc::new(Recorder(calls.clone()));
        let team = gateway_service(&engine, "organization:team");
        for method in [methods::QUEUE_MESSAGE, methods::QUEUE_COMMAND] {
            assert!(team.handle(method, serde_json::json!({})).await.is_err());
        }
        assert_eq!(calls.load(Ordering::SeqCst), 0, "work never ran directly");
        team.handle(methods::ENGINE_INFO, serde_json::json!({}))
            .await
            .unwrap();
        team.handle(methods::WATCH_SESSIONS, serde_json::json!({}))
            .await
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2, "reads are served");
        // A personal computer keeps the policy its delivery mode sets.
        let personal = gateway_service(&engine, "user-owner");
        personal
            .handle(methods::QUEUE_MESSAGE, serde_json::json!({}))
            .await
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::{
        Message,
        handshake::server::{Request, Response},
    };
    use zuse_protocol::cloud_gateway::{
        INFERENCE_LIMIT, INFERENCE_REPLY, INFERENCE_REQUEST, InferenceRequest, MAX_PAYLOAD,
        RUST_PROTOCOL, RUST_RPC,
    };

    struct NoRpc;
    #[async_trait::async_trait]
    impl zuse_rpc::RpcService for NoRpc {
        async fn handle(
            &self,
            _: &str,
            _: serde_json::Value,
        ) -> Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
            Err(zuse_rpc::RpcError::BadParams("unused".into()))
        }
    }

    type Socket = tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>;
    async fn accept(listener: &tokio::net::TcpListener) -> Socket {
        let (stream, _) = listener.accept().await.unwrap();
        tokio_tungstenite::accept_hdr_async(stream, |_: &Request, mut response: Response| {
            response
                .headers_mut()
                .insert("sec-websocket-protocol", RUST_PROTOCOL.parse().unwrap());
            Ok(response)
        })
        .await
        .unwrap()
    }

    /// A computer that can dial `gateway`, and a server that asks nothing of it.
    struct Computer {
        gateway: tokio::net::TcpListener,
        authority: Authority,
        identity: Identity,
        credentials: tokio::sync::watch::Sender<zuse_protocol::cloud::CloudRuntimeBootstrap>,
        _held: (
            AbortOnDropHandle<()>,
            tempfile::TempDir,
            tokio::sync::watch::Receiver<zuse_protocol::cloud::CloudRuntimeBootstrap>,
        ),
    }
    async fn computer(workspace: &'static str) -> Computer {
        let gateway = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", api.local_addr().unwrap());
        let api = AbortOnDropHandle::new(tokio::spawn(async move {
            let router = axum::Router::new().route(
                &format!("/v1/cloud/workspaces/{workspace}/runtime/lifecycle"),
                axum::routing::post(|| async { axum::Json(serde_json::json!({"directive":null})) }),
            );
            axum::serve(api, router).await.unwrap();
        }));
        let authority = Authority::new(&origin).unwrap();
        let root = tempfile::tempdir().unwrap();
        let mut identity = Identity::open(
            root.path(),
            &crate::IdentityBinding {
                workspace: workspace.into(),
                api_url: authority.origin(),
                incarnation: "storage".into(),
                generation: 1,
            },
            Some("fixture-boot"),
        )
        .unwrap();
        let boot: zuse_protocol::cloud::CloudRuntimeBootstrap = serde_json::from_value(serde_json::json!({
            "workspaceId": workspace, "zuseAccountId": "organization:team", "chatId": "chat",
            "initialSessionId": "session", "runtimeCredential": "runtime-fixture",
            "runtimeGeneration": 1, "gatewayEpoch": 1,
            "runtimeCredentialExpiresAt": 9_999_999_999_999i64,
            "gatewayUrl": format!("ws://{}/v1/cloud/workspaces/{workspace}/gateway", gateway.local_addr().unwrap()),
            "gatewayProtocol": RUST_PROTOCOL, "rpcProtocol": RUST_RPC,
            "sealedTranscriptKey": "unused",
        }))
        .unwrap();
        identity.set_bootstrap_for_test(boot.clone());
        let (credentials, updates) = tokio::sync::watch::channel(boot);
        Computer {
            gateway,
            authority,
            identity,
            credentials,
            _held: (api, root, updates),
        }
    }

    /// INF-22. Staging 2026-12-27: the relay and the socket each had a limit of
    /// their own, 2 MB, below what the agent sends and the server takes. The
    /// second photo of a chat failed that message and every later one.
    #[tokio::test]
    async fn the_largest_model_request_reaches_the_server_and_a_larger_one_is_refused() {
        const WORKSPACE: &str = "workspace-largest-request";
        let Computer {
            gateway,
            authority,
            mut identity,
            credentials,
            _held,
        } = computer(WORKSPACE).await;
        let stop = CancellationToken::new();
        let serving = serve(
            &authority,
            &mut identity,
            Arc::new(NoRpc),
            stop.clone(),
            None,
            credentials,
            None,
        );
        let relay = crate::inference_relay::start(WORKSPACE.into(), stop.clone())
            .await
            .unwrap();
        let around = serde_json::json!({"input": ""}).to_string().len();
        let body = serde_json::json!({"input": "a".repeat(INFERENCE_LIMIT - around)}).to_string();
        assert_eq!(body.len(), INFERENCE_LIMIT);
        let ask = reqwest::Client::new()
            .post(format!("{relay}/v1/inference/responses"))
            .header("authorization", "Bearer grant")
            .header("x-zuse-request-id", "request")
            .body(body)
            .send();
        let server = async {
            let mut socket = accept(&gateway).await;
            let answered = tokio::spawn(ask);
            let wire = loop {
                match socket.next().await {
                    Some(Ok(Message::Text(wire))) => break wire,
                    Some(Ok(_)) => {}
                    other => panic!("expected the relayed request, got {other:?}"),
                }
            };
            // What the server's own socket takes.
            assert!(wire.len() <= MAX_PAYLOAD, "{}", wire.len());
            let wire: serde_json::Value = serde_json::from_str(&wire).unwrap();
            assert_eq!(wire["type"], INFERENCE_REQUEST);
            socket
                .send(Message::Text(
                    serde_json::json!({"type":INFERENCE_REPLY,"reply":{"id":wire["request"]["id"],"status":200,"data":[],"done":true}})
                        .to_string()
                        .into(),
                ))
                .await
                .unwrap();
            assert_eq!(answered.await.unwrap().unwrap().status(), 200);
            let mut refused = zuse_rpc::cloud_inference::request(
                WORKSPACE,
                InferenceRequest {
                    id: "too-large".into(),
                    token: "grant".into(),
                    operation: "responses".into(),
                    headers: Default::default(),
                    body: "a".repeat(MAX_PAYLOAD).into(),
                },
            )
            .await
            .unwrap();
            assert_eq!(refused.recv().await.unwrap().status, Some(413));
            stop.cancel();
            while let Some(Ok(_)) = socket.next().await {}
        };
        // Only against a hang: a busy build machine takes over ten seconds.
        tokio::time::timeout(Duration::from_secs(90), async {
            tokio::join!(serving, server)
        })
        .await
        .unwrap()
        .0
        .unwrap();
    }

    // INF-12. Prod 2026-12-21: a new computer's first turn was relaying its
    // model stream when preparation finished; ending the preparation cycle
    // closed the gateway socket and the turn failed with
    // managed_inference_stream_interrupted.
    #[tokio::test]
    async fn finishing_preparation_hands_the_live_socket_on_with_its_relay_request() {
        const WORKSPACE: &str = "workspace-startup-handoff";
        let Computer {
            gateway,
            authority,
            mut identity,
            credentials,
            _held,
        } = computer(WORKSPACE).await;
        let service: Arc<dyn zuse_rpc::RpcService> = Arc::new(NoRpc);
        let deadline = Duration::from_secs(10);

        // Preparation: the first turn's model request is in flight on the
        // socket when preparation finishes and the cycle ends.
        let preparing = CancellationToken::new();
        let park = CancellationToken::new();
        let serving = serve(
            &authority,
            &mut identity,
            service.clone(),
            preparing.clone(),
            Some(park.clone()),
            credentials.clone(),
            None,
        );
        let server = async {
            let mut socket = accept(&gateway).await;
            let replies = zuse_rpc::cloud_inference::request(
                WORKSPACE,
                InferenceRequest {
                    id: "first-turn".into(),
                    token: "grant".into(),
                    operation: "responses".into(),
                    headers: Default::default(),
                    body: serde_json::Value::Null,
                },
            )
            .await
            .unwrap();
            let Some(Ok(Message::Text(wire))) = socket.next().await else {
                panic!("expected the relayed request")
            };
            let wire: serde_json::Value = serde_json::from_str(&wire).unwrap();
            assert_eq!(wire["type"], INFERENCE_REQUEST);
            park.cancel();
            preparing.cancel();
            (socket, replies)
        };
        let (carried, (mut socket, mut replies)) =
            tokio::time::timeout(deadline, async { tokio::join!(serving, server) })
                .await
                .unwrap();
        let carried = carried.unwrap().expect("the parked socket is handed on");

        // Between the two supervisors the socket keeps serving.
        socket
            .send(Message::Ping(b"still-there".to_vec().into()))
            .await
            .unwrap();
        assert_eq!(
            tokio::time::timeout(deadline, socket.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap(),
            Message::Pong(b"still-there".to_vec().into())
        );

        // Enrolled: the serving supervisor carries the same socket on.
        let enrolled = CancellationToken::new();
        let serving = serve(
            &authority,
            &mut identity,
            service,
            enrolled.clone(),
            None,
            credentials,
            Some(carried),
        );
        let server = async {
            socket
                .send(Message::Text(
                    serde_json::json!({"type":INFERENCE_REPLY,"reply":{"id":"first-turn","status":200,"data":b"reply".to_vec(),"done":true}})
                        .to_string()
                        .into(),
                ))
                .await
                .unwrap();
            assert_eq!(replies.recv().await.unwrap().data, b"reply");
            assert!(
                tokio::time::timeout(Duration::from_millis(500), gateway.accept())
                    .await
                    .is_err(),
                "startup dialled a second gateway socket"
            );
            enrolled.cancel();
            // Shutting down still closes the socket gracefully.
            loop {
                match socket.next().await {
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    _ => {}
                }
            }
        };
        let (ended, ()) = tokio::time::timeout(deadline, async { tokio::join!(serving, server) })
            .await
            .unwrap();
        assert!(ended.unwrap().is_none());
    }
}
