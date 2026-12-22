//! Real process-loss boundary: a fake ACP peer executes a real shell action and
//! SIGKILLs its Rust host before the host can write a terminal delivery ACK.
use super::*;
fn bootstrap(generation: i64) -> CloudRuntimeBootstrap {
    serde_json::from_value(json!({"workspaceId":"workspace","zuseAccountId":"owner","chatId":"session","initialSessionId":"session","runtimeCredential":"fixture-runtime","runtimeGeneration":generation,"gatewayEpoch":generation,"runtimeCredentialExpiresAt":9007199254740000i64,"gatewayUrl":"wss://fixture.invalid","gatewayProtocol":"fixture","sealedTranscriptKey":"fixture","runtimeStorage":{"format":"zuse-rust-engine-v1","storageIncarnationId":"disk"},"providerSandboxId":format!("machine-{generation}")})).unwrap()
}
fn lease(key: &CommandKey, generation: i64) -> RuntimeLease {
    let body=json!({"commandId":"command","sessionId":"session","clientMessageId":"message","text":"execute one action"}).to_string();
    let mut envelope:CommandEnvelope=serde_json::from_value(json!({"protocolVersion":3,"workspaceId":"workspace","sessionId":"session","commandId":"command","kind":"messages.send","fingerprint":key.fingerprint(body.as_bytes()),"schemaVersion":1,"keyVersion":1,"destructionFence":1,"createdAt":now_ms(),"iv":"","ciphertext":"","dependencies":[]})).unwrap();
    (envelope.iv, envelope.ciphertext) = key.encrypt(&envelope, body.as_bytes()).unwrap();
    RuntimeLease {
        command: envelope,
        workspace_sequence: 1,
        lease_token: format!("lease-{generation}"),
        lease_deadline: now_ms() + 120000,
        runtime_generation: generation,
        provider_sandbox_id: format!("machine-{generation}"),
        storage_incarnation_id: "disk".into(),
    }
}
#[test]
fn missing_ack_quarantine_preserves_terminal_receipts_and_rolls_back_cross_scope() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("retained.sqlite3");
    let db = Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE processed_commands(command_id TEXT PRIMARY KEY,processed_at INTEGER); CREATE TABLE zuse_cloud_storage_identity(singleton INTEGER PRIMARY KEY,workspace_id TEXT,account_id TEXT,storage_incarnation_id TEXT); INSERT INTO zuse_cloud_storage_identity VALUES(1,'workspace','owner','disk');").unwrap();
    drop(db);
    let key = CommandKey::parse(&B64.encode([73; 32])).unwrap();
    let lease = lease(&key, 1);
    let receipts = Receipts::open(&path).unwrap();
    receipts.bind(&lease).unwrap();
    let ack = RuntimeAcknowledgment {
        command_id: "command".into(),
        lease_token: "lease-1".into(),
        fingerprint: lease.command.fingerprint.clone(),
        state: AcknowledgmentState::Applied,
        category: None,
        result_iv: Some("original-iv".into()),
        result_ciphertext: Some("original-encrypted-terminal-result".into()),
    };
    receipts.save(&ack).unwrap();
    receipts.delivered(&ack).unwrap();
    assert_eq!(
        cold_recovery::quarantine_missing_ack(&path, &bootstrap(2), &key, Start::Cold).unwrap(),
        0
    );
    let db = Connection::open(&path).unwrap();
    let (saved, delivered): (String, i64) = db
        .query_row(
            "SELECT acknowledgment,delivered FROM zuse_cloud_command_receipts",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(saved, serde_json::to_string(&ack).unwrap());
    assert_eq!(delivered, 1);
    db.execute(
        "UPDATE zuse_cloud_command_receipts SET acknowledgment=NULL,delivered=0",
        [],
    )
    .unwrap();
    let mut other = bootstrap(2);
    other.zuse_account_id = "different-owner".into();
    assert!(cold_recovery::quarantine_missing_ack(&path, &other, &key, Start::Cold).is_err());
    let pending: i64 = db
        .query_row(
            "SELECT count(*) FROM zuse_cloud_command_receipts WHERE acknowledgment IS NULL",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(pending, 1);
    let claims: i64 = db
        .query_row("SELECT count(*) FROM processed_commands", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(claims, 0, "rejected scope must not mutate command claims");
    assert_eq!(
        cold_recovery::quarantine_missing_ack(&path, &bootstrap(2), &key, Start::Cold).unwrap(),
        1
    );
    let ack: RuntimeAcknowledgment = serde_json::from_str(
        &db.query_row(
            "SELECT acknowledgment FROM zuse_cloud_command_receipts",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(ack.state, AcknowledgmentState::OutcomeUnknown);
}
