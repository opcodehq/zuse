//! Lease pacing against a fixture server: gateway hints wake the mailbox,
//! an idle pushed runtime stays quiet, and a runtime without push long-polls.
use super::*;
use axum::{Json, Router, extract::State, routing::post};
use std::sync::atomic::{AtomicUsize, Ordering};
use zuse_rpc::cloud::CommandPush;

#[derive(Default)]
struct Admits(AtomicUsize, Zappers);
/// Zapper calls answered by the fixture engine. A call whose params carry
/// `"hold":true` keeps its thread until the test releases `gate`, the way a
/// Zapper command waits on the store's lock or a Drive request.
#[derive(Default)]
struct Zappers {
    answered: Mutex<Vec<String>>,
    gate: Arc<Mutex<()>>,
}
#[async_trait]
impl Executor for Admits {
    async fn admit_zapper_call(
        &self,
        call: &zuse_protocol::zapper_relay::Call,
        _: &str,
    ) -> Result<zuse_protocol::zapper_relay::Reply> {
        if call.params["hold"] == true {
            let gate = self.1.gate.clone();
            tokio::task::block_in_place(|| drop(gate.lock().unwrap()));
        }
        self.1
            .answered
            .lock()
            .unwrap()
            .push(call.command_id.clone());
        Ok(zuse_protocol::zapper_relay::Reply {
            command_id: call.command_id.clone(),
            result: Some(json!({"ok":true})),
            error: None,
            page: None,
        })
    }
    async fn admitted(&self, _: &MessageSend, _: &str) -> Result<bool> {
        Ok(false)
    }
    async fn native_admitted(&self, _: &CloudSessionCommand, _: &str) -> Result<bool> {
        Ok(false)
    }
    async fn admit_native(&self, _: &CloudSessionCommand, _: &str, _: i64) -> Result<()> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    async fn admit(&self, _: &MessageSend, _: &str, _: i64) -> Result<()> {
        bail!("native-only fixture")
    }
}
#[derive(Default)]
struct Server {
    swap_blocked: std::sync::atomic::AtomicBool,
    queued: Mutex<Vec<RuntimeLease>>,
    waits: Mutex<Vec<u64>>,
    /// Acknowledgments received: (command, state).
    acks: Mutex<Vec<(String, String)>>,
    /// Enqueued, with a gateway hint, while the next acknowledgment is
    /// being recorded: a call sent right after the previous one finished.
    on_ack: Mutex<Option<(RuntimeLease, Arc<CommandPush>)>>,
}
async fn ack(State(state): State<Arc<Server>>, Json(ack): Json<Value>) -> Json<Value> {
    let enqueue = state.on_ack.lock().unwrap().take();
    if let Some((lease, push)) = enqueue {
        state.queued.lock().unwrap().insert(0, lease);
        push.hint();
    }
    state.acks.lock().unwrap().push((
        ack["commandId"].as_str().unwrap().into(),
        ack["state"].as_str().unwrap().into(),
    ));
    Json(json!({"ok":true}))
}
fn zapper_call(key: &CommandKey, id: &str, params: Value, deadline_ms: i64) -> RuntimeLease {
    let call = zuse_protocol::zapper_relay::Call {
        command_id: id.into(),
        session_id: "zapper".into(),
        method: "ZapperCommand".into(),
        params,
    };
    let plain = serde_json::to_vec(&call).unwrap();
    let mut envelope:CommandEnvelope=serde_json::from_value(json!({"protocolVersion":3,"workspaceId":"workspace","sessionId":"zapper","commandId":id,"kind":zuse_protocol::zapper_relay::KIND,"fingerprint":key.fingerprint(&plain),"schemaVersion":1,"keyVersion":1,"destructionFence":0,"createdAt":now_ms(),"iv":"","ciphertext":"","dependencies":[]})).unwrap();
    (envelope.iv, envelope.ciphertext) = key.encrypt(&envelope, &plain).unwrap();
    RuntimeLease {
        command: envelope,
        workspace_sequence: 1,
        lease_token: format!("lease-{id}"),
        lease_deadline: now_ms() + deadline_ms,
        runtime_generation: 1,
        provider_sandbox_id: "machine".into(),
        storage_incarnation_id: "disk".into(),
    }
}
impl Server {
    fn requests(&self) -> usize {
        self.waits.lock().unwrap().len()
    }
}
fn command(key: &CommandKey, id: &str) -> RuntimeLease {
    let command: CloudSessionCommand = serde_json::from_value(
        json!({"commandId":id,"sessionId":format!("session-{id}"),"payload":{"kind":"interrupt"}}),
    )
    .unwrap();
    let plain = serde_json::to_vec(&command).unwrap();
    let mut envelope:CommandEnvelope=serde_json::from_value(json!({"protocolVersion":3,"workspaceId":"workspace","sessionId":command.session_id,"commandId":id,"kind":"zuse.session.interrupt","fingerprint":key.fingerprint(&plain),"schemaVersion":1,"keyVersion":1,"destructionFence":0,"createdAt":now_ms(),"iv":"","ciphertext":"","dependencies":[]})).unwrap();
    (envelope.iv, envelope.ciphertext) = key.encrypt(&envelope, &plain).unwrap();
    RuntimeLease {
        command: envelope,
        workspace_sequence: 1,
        lease_token: format!("lease-{id}"),
        lease_deadline: now_ms() + 60000,
        runtime_generation: 1,
        provider_sandbox_id: "machine".into(),
        storage_incarnation_id: "disk".into(),
    }
}
/// Hands out one queued command per lease, so draining takes several.
/// An empty long-poll holds briefly (scaled down from `waitMs`).
async fn lease(State(state): State<Arc<Server>>, Json(request): Json<Value>) -> Json<LeasePage> {
    let wait = request["waitMs"].as_u64().unwrap();
    state.waits.lock().unwrap().push(wait);
    let blocked = state.swap_blocked.load(Ordering::SeqCst);
    let next = if blocked {
        None
    } else {
        state.queued.lock().unwrap().pop()
    };
    if next.is_none() && wait > 0 {
        tokio::time::sleep(Duration::from_millis(wait / 100)).await;
    }
    Json(LeasePage {
        swap_retry_after_ms: blocked.then_some(50),
        leases: next.into_iter().collect(),
        nonterminal_count: 0,
        mailbox_revision: 1,
        fence_required: false,
    })
}
struct Fixture {
    server: Arc<Server>,
    executor: Arc<Admits>,
    key: CommandKey,
    cancel: CancellationToken,
    runtime: tokio::task::JoinHandle<Result<()>>,
    _dir: tempfile::TempDir,
}
async fn start(canonical: bool, push: Arc<CommandPush>) -> Fixture {
    start_inner(canonical, push, false).await
}
async fn start_inner(canonical: bool, push: Arc<CommandPush>, stalled_update: bool) -> Fixture {
    let key_bytes = B64.encode([23; 32]);
    let server = Arc::new(Server::default());
    let executor = Arc::new(Admits::default());
    let dir = tempfile::tempdir().unwrap();
    let database = dir.path().join("receipts.sqlite3");
    drop(Connection::open(&database).unwrap());
    let mut boot = json!({"workspaceId":"workspace","zuseAccountId":"owner","chatId":"thread","initialSessionId":"session","runtimeCredential":"synthetic","runtimeGeneration":1,"gatewayEpoch":1,"runtimeCredentialExpiresAt":9007199254740000i64,"gatewayUrl":"wss://fixture.invalid","gatewayProtocol":"fixture","sealedTranscriptKey":"synthetic","runtimeStorage":{"format":"zuse-rust-engine-v1","storageIncarnationId":"disk"},"providerSandboxId":"machine"});
    if canonical {
        boot["commandAdmissionVersion"] = json!(2);
        boot["commandDeliveryMode"] = json!("server-admitted-v2");
    }
    let boot: CloudRuntimeBootstrap = serde_json::from_value(boot).unwrap();
    let mailbox = Mailbox::new(
        &database,
        &boot,
        CommandKey::parse(&key_bytes).unwrap(),
        executor.clone(),
    )
    .unwrap()
    .with_command_push(push);
    assert_eq!(mailbox.canonical, canonical);
    let update_started = Arc::new(tokio::sync::Notify::new());
    let notify = update_started.clone();
    let app = Router::new()
        .route(
            "/v1/cloud/workspaces/workspace/runtime/update",
            axum::routing::get(move || async move {
                notify.notify_one();
                std::future::pending::<Json<zuse_protocol::cloud_runtime_updates::UpdateOffer>>()
                    .await
            }),
        )
        .route(
            "/v1/cloud/workspaces/workspace/runtime/commands/lease",
            post(lease),
        )
        .route(
            "/v1/cloud/workspaces/workspace/runtime/commands/ack",
            post(ack),
        )
        .with_state(server.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let authority = Authority::new(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    if stalled_update {
        struct Idle;
        impl crate::updates::Activity for Idle {
            fn turn_active(&self) -> bool {
                false
            }
            fn mailbox_quiescent(&self) -> bool {
                true
            }
        }
        let config = crate::updates::Config {
            data: dir.path().join("data"),
            binary: dir.path().join("runtime"),
            layout: crate::updates::Layout::Owned {
                journal: dir.path().join("journal"),
            },
            verifying_key: ed25519_dalek::SigningKey::from_bytes(&[7; 32]).verifying_key(),
            architecture: std::env::consts::ARCH.into(),
        };
        let updater = crate::updates::Updater::new(config, "a".repeat(64), vec![]).unwrap();
        let (_, boot_receiver) = watch::channel(boot.clone());
        authority.update_wake.wake();
        tokio::spawn(updater.run(
            authority.clone(),
            boot_receiver,
            Arc::new(Idle),
            cancel.clone(),
        ));
        tokio::time::timeout(Duration::from_secs(1), update_started.notified())
            .await
            .unwrap();
    }
    let (sender, receiver) = watch::channel(boot);
    let runtime = tokio::spawn(async move {
        let _sender = sender;
        mailbox.run(authority, receiver, token).await
    });
    Fixture {
        server,
        executor,
        key: CommandKey::parse(&key_bytes).unwrap(),
        cancel,
        runtime,
        _dir: dir,
    }
}
async fn until(what: &str, check: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !check() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
}

async fn pushed_runtime_leases_on_hints_and_drains(canonical: bool) {
    let push = Arc::new(CommandPush::default());
    push.received();
    let f = start(canonical, push.clone()).await;
    // Startup leases, then the pending connect hint leases once more; both
    // find nothing and the runtime stays quiet.
    until("the startup lease", || f.server.requests() >= 1).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let idle = f.server.requests();
    assert!(idle <= 2, "startup took {idle} leases");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        f.server.requests(),
        idle,
        "an idle pushed runtime does not poll"
    );
    assert!(f.server.waits.lock().unwrap().iter().all(|wait| *wait == 0));
    // Three commands arrive and the gateway sends one hint.
    *f.server.queued.lock().unwrap() = (0..3).map(|i| command(&f.key, &format!("c{i}"))).collect();
    push.hint();
    until("every command", || f.executor.0.load(Ordering::SeqCst) == 3).await;
    // It drains with back-to-back leases until one comes back empty.
    until("the empty lease", || {
        f.server.queued.lock().unwrap().is_empty() && f.server.requests() >= idle + 4
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let settled = f.server.requests();
    assert!(
        (idle + 4..=idle + 7).contains(&settled),
        "drained with {settled} leases, then idle"
    );
    assert!(f.server.waits.lock().unwrap().iter().all(|wait| *wait == 0));
    // Losing the gateway switches straight to long-polling.
    push.disconnected();
    until("long-polling", || {
        f.server.waits.lock().unwrap().last() == Some(&(pacing::LONG_POLL_MS as u64))
    })
    .await;
    f.cancel.cancel();
    f.runtime.await.unwrap().unwrap();
}

#[tokio::test]
async fn concurrent_mailbox_leases_on_hints_and_drains_until_empty() {
    pushed_runtime_leases_on_hints_and_drains(true).await;
}

#[tokio::test]
async fn first_command_after_wake_is_admitted_while_update_status_never_responds() {
    let push = Arc::new(CommandPush::default());
    let fixture = start_inner(true, push.clone(), true).await;
    fixture
        .server
        .queued
        .lock()
        .unwrap()
        .push(command(&fixture.key, "first-after-wake"));
    push.received();
    tokio::time::timeout(Duration::from_secs(1), async {
        while fixture.executor.0.load(Ordering::SeqCst) != 1 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("an updater outage must add no admission wait");
    fixture.cancel.cancel();
    fixture.runtime.await.unwrap().unwrap();
}

#[tokio::test]
async fn review_consumed_push_during_swap_does_not_wait_sixty_seconds() {
    for canonical in [false, true] {
        let push = Arc::new(CommandPush::default());
        push.received();
        let f = start(canonical, push.clone()).await;
        until("startup", || f.server.requests() > 0).await;
        f.server.swap_blocked.store(true, Ordering::SeqCst);
        f.server
            .queued
            .lock()
            .unwrap()
            .push(command(&f.key, "during-swap"));
        let before = f.server.requests();
        push.hint();
        until("empty fenced fetch", || f.server.requests() > before).await;
        assert_eq!(f.executor.0.load(Ordering::SeqCst), 0);
        let completed = tokio::time::Instant::now();
        f.server.swap_blocked.store(false, Ordering::SeqCst);
        // No second push: the fence metadata alone guarantees a short retry.
        tokio::time::timeout(Duration::from_secs(2), async {
            while f.executor.0.load(Ordering::SeqCst) != 1 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert!(completed.elapsed() < Duration::from_secs(2));
        f.cancel.cancel();
        f.runtime.await.unwrap().unwrap();
    }
}

/// The relay's prod failure: a Zapper was configured, and the pause sent a
/// moment later, while the configure was being acknowledged, never ran.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_zapper_call_sent_while_the_previous_one_is_acknowledged_runs_at_once() {
    for canonical in [true, false] {
        let push = Arc::new(CommandPush::default());
        push.received();
        let f = start(canonical, push.clone()).await;
        until("startup", || f.server.requests() > 0).await;
        for round in 0..10 {
            let (first, second) = (format!("configure-{round}"), format!("pause-{round}"));
            let pause = zapper_call(&f.key, &second, json!({"zapperId":"zapper"}), 60_000);
            *f.server.on_ack.lock().unwrap() = Some((pause, push.clone()));
            f.server.queued.lock().unwrap().push(zapper_call(
                &f.key,
                &first,
                json!({"zapperId":"zapper"}),
                60_000,
            ));
            push.hint();
            // Far inside the 60 s safety timer: only the hint can do this.
            tokio::time::timeout(Duration::from_secs(2), async {
                while !f
                    .server
                    .acks
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|(id, _)| *id == second)
                {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap_or_else(|_| {
                panic!("round {round} (canonical {canonical}): pause not acknowledged")
            });
        }
        let answered = f.executor.1.answered.lock().unwrap().len();
        assert_eq!(answered, 20);
        f.cancel.cancel();
        f.runtime.await.unwrap().unwrap();
    }
}

/// A Zapper call whose engine work holds its thread must not stop the
/// mailbox: the next command is leased and admitted meanwhile, and the held
/// call is acknowledged as uncertain when its lease runs out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_zapper_call_that_holds_its_thread_does_not_stall_the_mailbox() {
    for canonical in [true, false] {
        let push = Arc::new(CommandPush::default());
        push.received();
        let f = start(canonical, push.clone()).await;
        until("startup", || f.server.requests() > 0).await;
        let gate = f.executor.1.gate.clone();
        let held = gate.lock().unwrap();
        f.server.queued.lock().unwrap().push(zapper_call(
            &f.key,
            "held",
            json!({"zapperId":"zapper","hold":true}),
            500,
        ));
        push.hint();
        until("the held call's lease", || {
            f.server.queued.lock().unwrap().is_empty()
        })
        .await;
        f.server
            .queued
            .lock()
            .unwrap()
            .push(command(&f.key, "after-held"));
        push.hint();
        until("the next command, while the call is held", || {
            f.executor.0.load(Ordering::SeqCst) == 1
        })
        .await;
        until("the held call's uncertain acknowledgment", || {
            f.server
                .acks
                .lock()
                .unwrap()
                .iter()
                .any(|(id, state)| id == "held" && state == "outcome-unknown")
        })
        .await;
        drop(held);
        f.cancel.cancel();
        f.runtime.await.unwrap().unwrap();
    }
}
