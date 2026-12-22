//! ZUSE-303: a message admitted around an in-place update swap is delivered
//! exactly once. The previous process closes execution before it stops, so a
//! command it was still admitting never reached an agent: the next process
//! admits it again under the same identity instead of declaring it lost.
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Default)]
struct Recording {
    /// Admissions that started, and quarantines asked for.
    admissions: AtomicUsize,
    quarantines: AtomicUsize,
    /// Admission never finishes: the process stops while it waits on inputs.
    hang: bool,
    /// Admission finds execution parked this many times first.
    parked: AtomicUsize,
}
#[async_trait]
impl Executor for Recording {
    async fn quarantine(&self, _: &str, _: &str, _: &str) -> Result<()> {
        self.quarantines.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    async fn admitted(&self, _: &MessageSend, _: &str) -> Result<bool> {
        Ok(false)
    }
    async fn native_admitted(&self, _: &CloudSessionCommand, _: &str) -> Result<bool> {
        Ok(false)
    }
    async fn admit_native(&self, _: &CloudSessionCommand, _: &str, _: i64) -> Result<()> {
        self.admissions.fetch_add(1, Ordering::SeqCst);
        if self.hang {
            std::future::pending::<()>().await;
        }
        let left = self.parked.load(Ordering::SeqCst);
        if left > 0 {
            self.parked.store(left - 1, Ordering::SeqCst);
            // What the engine's execution admission returns while an update
            // or CLI adoption holds the boundary.
            bail!("runtime_execution_parked");
        }
        Ok(())
    }
    async fn admit(&self, _: &MessageSend, _: &str, _: i64) -> Result<()> {
        unreachable!("only session commands in these tests")
    }
}
fn boot() -> CloudRuntimeBootstrap {
    serde_json::from_value(json!({"workspaceId":"workspace","zuseAccountId":"owner","chatId":"thread","initialSessionId":"session","runtimeCredential":"synthetic","runtimeGeneration":1,"gatewayEpoch":1,"runtimeCredentialExpiresAt":9007199254740000i64,"gatewayUrl":"wss://fixture.invalid","gatewayProtocol":"fixture","sealedTranscriptKey":"synthetic","runtimeStorage":{"format":"zuse-rust-engine-v1","storageIncarnationId":"disk"},"providerSandboxId":"machine","commandAdmissionVersion":2,"commandDeliveryMode":"server-admitted-v2"})).unwrap()
}
fn key() -> CommandKey {
    CommandKey::parse(&B64.encode([31; 32])).unwrap()
}
fn lease(id: &str, deadline: i64) -> RuntimeLease {
    let key = key();
    let command: CloudSessionCommand = serde_json::from_value(json!({"commandId":id,"sessionId":"session","payload":{"kind":"run","messageId":format!("message-{id}"),"request":{"prompt":"look at this image","cwd":".","harness":"codex","model":"fixture","sandbox":"workspace-write"}}})).unwrap();
    let plain = serde_json::to_vec(&command).unwrap();
    let mut envelope:CommandEnvelope=serde_json::from_value(json!({"protocolVersion":3,"workspaceId":"workspace","sessionId":"session","commandId":id,"kind":"zuse.session.run","fingerprint":key.fingerprint(&plain),"schemaVersion":1,"keyVersion":1,"destructionFence":0,"createdAt":now_ms(),"iv":"","ciphertext":"","dependencies":[]})).unwrap();
    (envelope.iv, envelope.ciphertext) = key.encrypt(&envelope, &plain).unwrap();
    RuntimeLease {
        command: envelope,
        workspace_sequence: 1,
        lease_token: format!("lease-{id}"),
        lease_deadline: deadline,
        runtime_generation: 1,
        provider_sandbox_id: "machine".into(),
        storage_incarnation_id: "disk".into(),
    }
}
fn mailbox(database: &Path, executor: Arc<Recording>, start: Start) -> Mailbox {
    Mailbox::new(database, &boot(), key(), executor)
        .unwrap()
        .with_start(start)
}
fn database(dir: &Path) -> std::path::PathBuf {
    let database = dir.join("receipts.sqlite3");
    let db = Connection::open(&database).unwrap();
    db.execute_batch("CREATE TABLE processed_commands(command_id TEXT PRIMARY KEY,processed_at INTEGER); CREATE TABLE zuse_cloud_storage_identity(singleton INTEGER PRIMARY KEY,workspace_id TEXT,account_id TEXT,storage_incarnation_id TEXT); INSERT INTO zuse_cloud_storage_identity VALUES(1,'workspace','owner','disk');").unwrap();
    database
}
fn saved(database: &Path, id: &str) -> Option<RuntimeAcknowledgment> {
    Connection::open(database)
        .unwrap()
        .query_row(
            "SELECT acknowledgment FROM zuse_cloud_command_receipts WHERE command_id=?1",
            [id],
            |row| row.get::<_, Option<String>>(0),
        )
        .unwrap()
        .map(|ack| serde_json::from_str(&ack).unwrap())
}
/// The swap lands between lease and admission: the old process took the
/// lease and was still admitting (preparing an image) when it stopped.
async fn stopped_while_admitting(database: &Path, id: &str) {
    let old = Arc::new(Recording {
        hang: true,
        ..Default::default()
    });
    let before = mailbox(database, old.clone(), Start::Cold);
    let lease = lease(id, now_ms() + 30_000);
    // The swap drops the mailbox future mid-admission.
    assert!(
        tokio::time::timeout(Duration::from_millis(50), before.apply(&lease))
            .await
            .is_err()
    );
    assert_eq!(old.admissions.load(Ordering::SeqCst), 1);
    assert!(saved(database, id).is_none(), "no acknowledgment was saved");
}

/// INVARIANT UPD-20: after a planned update swap, a command the previous
/// process was admitting is admitted again exactly once and acknowledged
/// applied with its original lease, never quarantined. Before ZUSE-303 boot
/// recovery declared it lost ("outcome unknown") and the message never ran.
#[tokio::test]
async fn a_command_admitting_at_an_update_swap_is_admitted_again_once() {
    let dir = tempfile::tempdir().unwrap();
    let database = database(dir.path());
    stopped_while_admitting(&database, "image").await;

    // The next process starts: cold recovery runs before the engine opens.
    assert_eq!(
        cold_recovery::quarantine_missing_ack(&database, &boot(), &key(), Start::AfterUpdateSwap)
            .unwrap(),
        0,
        "nothing is quarantined after a planned swap"
    );
    let claims: i64 = Connection::open(&database)
        .unwrap()
        .query_row("SELECT count(*) FROM processed_commands", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(claims, 0, "the command stays runnable");

    let next = Arc::new(Recording::default());
    let after = mailbox(&database, next.clone(), Start::AfterUpdateSwap);
    after.recover().await.unwrap();
    assert_eq!(next.admissions.load(Ordering::SeqCst), 1);
    assert_eq!(next.quarantines.load(Ordering::SeqCst), 0);
    let ack = saved(&database, "image").unwrap();
    assert_eq!(ack.state, AcknowledgmentState::Applied);
    assert_eq!(
        ack.lease_token, "lease-image",
        "acknowledged under its lease"
    );

    // A second recovery (the mailbox restarting) and a redelivery of the same
    // lease reuse the receipt: the command is never admitted twice.
    after.recover().await.unwrap();
    let again = after
        .apply(&lease("image", now_ms() + 30_000))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(again.state, AcknowledgmentState::Applied);
    assert_eq!(next.admissions.load(Ordering::SeqCst), 1);
}

/// Two swaps back to back: the process started by the first swap is itself
/// replaced while it replays. The third process still admits it once more
/// (admission is keyed by the command) and acknowledges it applied.
#[tokio::test]
async fn back_to_back_swaps_still_deliver_the_command() {
    let dir = tempfile::tempdir().unwrap();
    let database = database(dir.path());
    stopped_while_admitting(&database, "image").await;
    let second = Arc::new(Recording {
        hang: true,
        ..Default::default()
    });
    let replaying = mailbox(&database, second.clone(), Start::AfterUpdateSwap);
    assert!(
        tokio::time::timeout(Duration::from_millis(50), replaying.recover())
            .await
            .is_err()
    );
    assert!(saved(&database, "image").is_none());
    let third = Arc::new(Recording::default());
    mailbox(&database, third.clone(), Start::AfterUpdateSwap)
        .recover()
        .await
        .unwrap();
    assert_eq!(third.quarantines.load(Ordering::SeqCst), 0);
    assert_eq!(
        saved(&database, "image").unwrap().state,
        AcknowledgmentState::Applied
    );
}

/// A crash or cold boot cannot know whether the command reached an agent:
/// it stays quarantined, as before.
#[tokio::test]
async fn a_cold_start_still_quarantines_an_unacknowledged_command() {
    let dir = tempfile::tempdir().unwrap();
    let database = database(dir.path());
    stopped_while_admitting(&database, "image").await;
    let next = Arc::new(Recording::default());
    let after = mailbox(&database, next.clone(), Start::Cold);
    after.recover().await.unwrap();
    assert_eq!(next.admissions.load(Ordering::SeqCst), 0);
    assert_eq!(next.quarantines.load(Ordering::SeqCst), 1);
    assert_eq!(
        saved(&database, "image").unwrap().state,
        AcknowledgmentState::OutcomeUnknown
    );
}

/// A lease from an older computer generation is never replayed, even after
/// a swap: that computer may have run it.
#[tokio::test]
async fn an_older_generation_lease_is_quarantined_even_after_a_swap() {
    let dir = tempfile::tempdir().unwrap();
    let database = database(dir.path());
    // Leased by generation 1; the computer now runs generation 2.
    Receipts::open(&database)
        .unwrap()
        .bind(&lease("image", now_ms() + 30_000))
        .unwrap();
    let mut later = boot();
    later.runtime_generation = 2;
    assert_eq!(
        cold_recovery::quarantine_missing_ack(&database, &later, &key(), Start::AfterUpdateSwap)
            .unwrap(),
        1
    );
    assert_eq!(
        saved(&database, "image").unwrap().state,
        AcknowledgmentState::OutcomeUnknown
    );
}

/// A message leased while an update briefly holds the execution boundary
/// waits for it to reopen instead of ending "outcome unknown" with nothing
/// run (before ZUSE-303 it was acknowledged outcome unknown at once).
#[tokio::test]
async fn admission_waits_out_a_parked_boundary_within_its_lease() {
    let dir = tempfile::tempdir().unwrap();
    let database = database(dir.path());
    let executor = Arc::new(Recording {
        parked: AtomicUsize::new(2),
        ..Default::default()
    });
    let ack = mailbox(&database, executor.clone(), Start::Cold)
        .apply(&lease("image", now_ms() + 30_000))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ack.state, AcknowledgmentState::Applied);
    assert_eq!(executor.admissions.load(Ordering::SeqCst), 3);
}

/// INVARIANT UPD-21 (ZUSE-303, 2026-12-22: after an image message lost at a
/// swap, every later message in the conversation also never ran): the server
/// granted a lease to the long poll of the process the swap had just
/// replaced, so no process ever received it. Its expiry fenced the whole
/// mailbox for this generation. The fenced page now names the expired lease
/// and the runtime admits it once (it has no receipt: nothing ran) and
/// acknowledges it under that lease, which lifts the fence. Before, the
/// runtime only failed with `runtime_mailbox_fence_required` until the
/// computer was relaunched.
#[tokio::test]
async fn a_lease_granted_to_a_replaced_process_is_admitted_and_lifts_the_fence() {
    use axum::{Json, Router, extract::State, routing::post};
    #[derive(Default)]
    struct Server {
        acks: Mutex<Vec<RuntimeAcknowledgment>>,
        polls: AtomicUsize,
    }
    let lost = lease("image", now_ms() - 1_000);
    let fenced = lost.clone();
    let server = Arc::new(Server::default());
    let app = Router::new()
        .route(
            "/v1/cloud/workspaces/workspace/runtime/commands/lease",
            post(move |State(server): State<Arc<Server>>| {
                let lost = fenced.clone();
                async move {
                    server.polls.fetch_add(1, Ordering::SeqCst);
                    let answered = server
                        .acks
                        .lock()
                        .unwrap()
                        .iter()
                        .any(|ack| ack.command_id == "image" && ack.lease_token == "lease-image");
                    if !answered {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    } else {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                    Json(LeasePage {
                        swap_retry_after_ms: None,
                        leases: Vec::new(),
                        nonterminal_count: i64::from(!answered),
                        mailbox_revision: 1,
                        fence_required: !answered,
                        expired: if answered { Vec::new() } else { vec![lost] },
        settings: Vec::new(),
                    })
                }
            }),
        )
        .route(
            "/v1/cloud/workspaces/workspace/runtime/commands/ack",
            post(
                |State(server): State<Arc<Server>>, Json(ack): Json<RuntimeAcknowledgment>| async move {
                    server.acks.lock().unwrap().push(ack);
                    Json(json!({"ok":true}))
                },
            ),
        )
        .with_state(server.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let authority = Authority::new(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let dir = tempfile::tempdir().unwrap();
    let database = database(dir.path());
    let executor = Arc::new(Recording::default());
    let mailbox = Arc::new(mailbox(&database, executor.clone(), Start::Cold));
    let (_boot, watched) = watch::channel(boot());
    let cancel = CancellationToken::new();
    let running = {
        let (mailbox, cancel) = (mailbox.clone(), cancel.clone());
        tokio::spawn(async move { mailbox.run(authority, watched, cancel).await })
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        while server.polls.load(Ordering::SeqCst) < 4 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the mailbox keeps polling once the fence lifts");
    assert!(
        !running.is_finished(),
        "the mailbox did not fail on the fence"
    );
    assert_eq!(
        executor.admissions.load(Ordering::SeqCst),
        1,
        "admitted once"
    );
    assert_eq!(executor.quarantines.load(Ordering::SeqCst), 0);
    let acks = server.acks.lock().unwrap().clone();
    assert_eq!(acks.len(), 1, "acknowledged once");
    assert_eq!(acks[0].state, AcknowledgmentState::Applied);
    assert_eq!(acks[0].lease_token, "lease-image");
    cancel.cancel();
    running.await.unwrap().unwrap();
}

/// A fenced lease this process did receive and answer replays its saved
/// acknowledgment; it is never admitted again.
#[tokio::test]
async fn an_expired_lease_with_a_receipt_replays_its_acknowledgment() {
    let dir = tempfile::tempdir().unwrap();
    let database = database(dir.path());
    let executor = Arc::new(Recording::default());
    let mailbox = mailbox(&database, executor.clone(), Start::Cold);
    mailbox
        .apply(&lease("image", now_ms() + 30_000))
        .await
        .unwrap()
        .unwrap();
    let mut expired = lease("image", now_ms() - 1_000);
    expired.lease_token = "lease-again".into();
    let mut answered = std::collections::BTreeSet::new();
    assert!(
        mailbox
            .reclaim_expired(&[expired.clone()], &mut answered)
            .await
            .unwrap()
    );
    assert_eq!(executor.admissions.load(Ordering::SeqCst), 1);
    let ack = saved(&database, "image").unwrap();
    assert_eq!(ack.state, AcknowledgmentState::Applied);
    assert_eq!(ack.lease_token, "lease-again");
    // Once per run: a fence that outlives the answer is a real fence.
    assert!(
        !mailbox
            .reclaim_expired(&[expired], &mut answered)
            .await
            .unwrap()
    );
}
