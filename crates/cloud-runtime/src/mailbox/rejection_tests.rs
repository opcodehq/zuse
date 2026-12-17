//! A refusal made before any side effect is definitive; anything else that
//! fails during admission stays uncertain.
use super::*;

/// Fails admission the way the engine executor would.
enum Failing {
    /// A check that ran before anything was written.
    Validation(&'static str),
    /// A failure after a write (an imported file, a settings change).
    AfterWrite,
}
#[async_trait]
impl Executor for Failing {
    async fn admitted(&self, _: &MessageSend, _: &str) -> Result<bool> {
        Ok(false)
    }
    async fn native_admitted(&self, _: &CloudSessionCommand, _: &str) -> Result<bool> {
        Ok(false)
    }
    async fn admit_native(&self, _: &CloudSessionCommand, _: &str, _: i64) -> Result<()> {
        match self {
            Self::Validation(code) => {
                require(false, code)?;
                unreachable!()
            }
            Self::AfterWrite => bail!("cloud_asset_import_failed"),
        }
    }
    async fn admit(&self, _: &MessageSend, _: &str, _: i64) -> Result<()> {
        match self {
            Self::Validation(code) => Err(reject(code)),
            Self::AfterWrite => bail!("engine_queue_write_failed"),
        }
    }
}
fn lease(key: &CommandKey, id: &str) -> RuntimeLease {
    let command: CloudSessionCommand = serde_json::from_value(json!({"commandId":id,"sessionId":"session","payload":{"kind":"run","messageId":format!("message-{id}"),"request":{"prompt":"fixture","cwd":".","harness":"codex","model":"fixture","sandbox":"workspace-write","attachments":["/outside/uploads.png"]}}})).unwrap();
    let plain = serde_json::to_vec(&command).unwrap();
    let mut envelope:CommandEnvelope=serde_json::from_value(json!({"protocolVersion":3,"workspaceId":"workspace","sessionId":"session","commandId":id,"kind":"zuse.session.run","fingerprint":key.fingerprint(&plain),"schemaVersion":1,"keyVersion":1,"destructionFence":0,"createdAt":now_ms(),"iv":"","ciphertext":"","dependencies":[]})).unwrap();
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
fn mailbox(dir: &Path, executor: Failing) -> (Mailbox, CommandKey) {
    let database = dir.join("receipts.sqlite3");
    drop(Connection::open(&database).unwrap());
    let boot:CloudRuntimeBootstrap=serde_json::from_value(json!({"workspaceId":"workspace","zuseAccountId":"owner","chatId":"thread","initialSessionId":"session","runtimeCredential":"synthetic","runtimeGeneration":1,"gatewayEpoch":1,"runtimeCredentialExpiresAt":9007199254740000i64,"gatewayUrl":"wss://fixture.invalid","gatewayProtocol":"fixture","sealedTranscriptKey":"synthetic","runtimeStorage":{"format":"zuse-rust-engine-v1","storageIncarnationId":"disk"},"providerSandboxId":"machine","commandAdmissionVersion":2,"commandDeliveryMode":"server-admitted-v2"})).unwrap();
    let key = CommandKey::parse(&B64.encode([23; 32])).unwrap();
    let mailbox = Mailbox::new(
        &database,
        &boot,
        CommandKey::parse(&B64.encode([23; 32])).unwrap(),
        Arc::new(executor),
    )
    .unwrap();
    (mailbox, key)
}

#[tokio::test]
async fn a_failure_after_a_write_stays_outcome_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let (mailbox, key) = mailbox(dir.path(), Failing::AfterWrite);
    let ack = mailbox
        .apply(&lease(&key, "uncertain"))
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(ack.state, AcknowledgmentState::OutcomeUnknown));
    assert_eq!(
        ack.category.as_deref(),
        Some("runtime-admission-not-proven")
    );
}

/// A Slack request on a team computer keeps its Slack label (author and
/// channel) and the member it acts for; an app message there is labelled with
/// its member instead, and only the server's Slack marker may carry a label.
#[test]
fn a_slack_request_on_a_team_computer_keeps_its_slack_label() {
    let dir = tempfile::tempdir().unwrap();
    let database = dir.path().join("receipts.sqlite3");
    drop(Connection::open(&database).unwrap());
    let boot:CloudRuntimeBootstrap=serde_json::from_value(json!({"workspaceId":"workspace","zuseAccountId":"organization:org","chatId":"thread","initialSessionId":"session","runtimeCredential":"synthetic","runtimeGeneration":1,"gatewayEpoch":1,"runtimeCredentialExpiresAt":9007199254740000i64,"gatewayUrl":"wss://fixture.invalid","gatewayProtocol":"fixture","sealedTranscriptKey":"synthetic","runtimeStorage":{"format":"zuse-rust-engine-v1","storageIncarnationId":"disk"},"providerSandboxId":"machine"})).unwrap();
    let key = CommandKey::parse(&B64.encode([23; 32])).unwrap();
    let mailbox = Mailbox::new(
        &database,
        &boot,
        CommandKey::parse(&B64.encode([23; 32])).unwrap(),
        Arc::new(Failing::AfterWrite),
    )
    .unwrap();
    let member =
        json!({"subject":"alice","membershipId":"m","organizationId":"org","role":"member"});
    let sealed = |actor: Value| {
        let plain = serde_json::to_vec(&json!({"commandId":"slack-1","sessionId":"session","clientMessageId":"slack-1-message","text":"Request from Slack (thread 1):\n\nwhat is this repo about?","source":{"_tag":"slack","text":"what is this repo about?","author":"Ada Lovelace","channel":"zapper-staging"}})).unwrap();
        let mut envelope:CommandEnvelope=serde_json::from_value(json!({"protocolVersion":3,"workspaceId":"workspace","sessionId":"session","commandId":"slack-1","kind":"messages.send","fingerprint":key.fingerprint(&plain),"schemaVersion":1,"keyVersion":1,"destructionFence":0,"createdAt":now_ms(),"iv":"","ciphertext":"","dependencies":[],"actor":actor})).unwrap();
        (envelope.iv, envelope.ciphertext) = key.encrypt(&envelope, &plain).unwrap();
        envelope
    };
    let slack = sealed(json!({"kind":"slack","member":member}));
    let Ok(DecodedCommand::Message(payload)) = mailbox.decode(&slack) else {
        panic!("a Slack request from a team member decodes");
    };
    assert!(matches!(
        &payload.source,
        Some(zuse_protocol::slack::MessageSource::Slack { text, author: Some(author), channel: Some(channel) })
            if text == "what is this repo about?" && author == "Ada Lovelace" && channel == "zapper-staging"
    ));
    // The same label from an app sender is refused: only Slack ingress may set it.
    assert!(mailbox.decode(&sealed(member)).is_err());
    // A Slack marker without a team member can't run on a team computer.
    assert!(mailbox.decode(&sealed(json!({"kind":"slack"}))).is_err());
}

/// On a computer that takes server-admitted commands, a Slack request is a run
/// that carries its Slack label; the label counts only with the server's Slack
/// marker, and an app sender's run is labelled with its member.
#[test]
fn a_slack_run_keeps_its_slack_label_only_with_the_slack_marker() {
    let dir = tempfile::tempdir().unwrap();
    let database = dir.path().join("receipts.sqlite3");
    drop(Connection::open(&database).unwrap());
    let boot: CloudRuntimeBootstrap = serde_json::from_value(json!({"workspaceId":"workspace","zuseAccountId":"organization:org","chatId":"thread","initialSessionId":"session","runtimeCredential":"synthetic","runtimeGeneration":1,"gatewayEpoch":1,"runtimeCredentialExpiresAt":9007199254740000i64,"gatewayUrl":"wss://fixture.invalid","gatewayProtocol":"fixture","sealedTranscriptKey":"synthetic","runtimeStorage":{"format":"zuse-rust-engine-v1","storageIncarnationId":"disk"},"providerSandboxId":"machine","commandAdmissionVersion":2,"commandDeliveryMode":"server-admitted-v2"})).unwrap();
    let key = CommandKey::parse(&B64.encode([23; 32])).unwrap();
    let mailbox = Mailbox::new(
        &database,
        &boot,
        CommandKey::parse(&B64.encode([23; 32])).unwrap(),
        Arc::new(Failing::AfterWrite),
    )
    .unwrap();
    let member =
        json!({"subject":"alice","membershipId":"m","organizationId":"org","role":"member"});
    let sealed = |actor: Value| {
        let plain = serde_json::to_vec(&json!({"commandId":"slack-run","sessionId":"session","source":{"_tag":"slack","text":"what is this repo about?","author":"Ada Lovelace","channel":"zapper-staging"},"payload":{"kind":"run","messageId":"message","request":{"prompt":"Request from Slack:\n\nwhat is this repo about?","cwd":".","harness":"codex","model":"fixture","sandbox":"workspace-write"}}})).unwrap();
        let mut envelope: CommandEnvelope = serde_json::from_value(json!({"protocolVersion":3,"workspaceId":"workspace","sessionId":"session","commandId":"slack-run","kind":"zuse.session.run","fingerprint":key.fingerprint(&plain),"schemaVersion":1,"keyVersion":1,"destructionFence":0,"createdAt":now_ms(),"iv":"","ciphertext":"","dependencies":[],"actor":actor})).unwrap();
        (envelope.iv, envelope.ciphertext) = key.encrypt(&envelope, &plain).unwrap();
        envelope
    };
    let Ok(DecodedCommand::Session(run)) =
        mailbox.decode(&sealed(json!({"kind":"slack","member":member})))
    else {
        panic!("a Slack run from a team member decodes");
    };
    assert!(matches!(
        &run.author,
        Some(zuse_protocol::slack::MessageSource::Slack { author: Some(author), channel: Some(channel), .. })
            if author == "Ada Lovelace" && channel == "zapper-staging"
    ));
    assert!(run.source.is_none());
    // Without the server's Slack marker the payload's label is ignored and
    // the run is labelled with its member.
    let Ok(DecodedCommand::Session(run)) = mailbox.decode(&sealed(member)) else {
        panic!("an app run decodes");
    };
    assert!(matches!(
        &run.author,
        Some(zuse_protocol::slack::MessageSource::Member { subject, .. }) if subject == "alice"
    ));
}
