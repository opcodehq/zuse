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
    let mut old = lease("image", now_ms() + 30_000);
    old.runtime_generation = 0;
    Receipts::open(&database).unwrap().bind(&old).unwrap();
    assert_eq!(
        cold_recovery::quarantine_missing_ack(&database, &boot(), &key(), Start::AfterUpdateSwap)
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
