//! A signed-in user's chat on this computer runs its agent with this
//! computer's agent logins, whichever Zuse account is signed in. Nothing is
//! claimed, recorded or refused per account.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;
use zuse_doc::{MessageRole, MessageStatus, SessionCommandPayload, SessionCommandStatus};
use zuse_protocol::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SteeringMode,
};
use zuse_providers::{Harness, HarnessError, RunControls};

use crate::{EngineCore, HarnessRegistry};

pub(crate) const CHAT: &str = "signed-in-local-chat";

struct AckHarness;

#[async_trait]
impl Harness for AckHarness {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Ack"
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::TurnBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[ReasoningLevel::Medium]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        _controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let events: Vec<Result<AgentEvent, HarnessError>> = vec![
            Ok(AgentEvent::SessionStarted {
                harness: HarnessId::Mock,
                model: "mock-1".into(),
                tools: vec![],
                cwd: request.cwd.clone(),
                session_id: "sess-signed-in".into(),
                assistant_message_id: "a-1".into(),
            }),
            Ok(AgentEvent::TextDelta {
                text: format!("ack: {}", request.prompt),
            }),
            Ok(AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: Some("sess-signed-in".into()),
            }),
        ];
        Ok(futures::stream::iter(events).boxed())
    }
}

fn run_payload() -> SessionCommandPayload {
    SessionCommandPayload::Run {
        request: RunRequest {
            plan: false,
            mcp: None,
            prompt: "hello from this computer".into(),
            harness: None,
            model: None,
            reasoning: None,
            model_options: Default::default(),
            cwd: "~".into(),
            sandbox: SandboxLevel::WorkspaceWrite,
            auto_approve: true,
            attachments: Vec::new(),
            worktree: None,
            resume: None,
        },
        message_id: "msg-signed-in-1".into(),
    }
}

/// Wait for the chat's first run to complete, or return its refusal.
pub(crate) async fn first_run(core: &EngineCore) -> Result<(), Option<String>> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let handle = core.doc_host.open(CHAT).unwrap();
        let commands = handle.doc().read_commands().unwrap();
        if let Some(rejected) = commands
            .iter()
            .find(|c| c.status == SessionCommandStatus::Rejected)
        {
            return Err(rejected.resolution.clone());
        }
        // A refusal also writes a complete assistant entry (its error part)
        // before the command is marked rejected, so only an entry without an
        // error part is a turn the agent ran.
        let completed = handle
            .doc()
            .read_entries()
            .unwrap_or_default()
            .iter()
            .any(|e| {
                e.role == MessageRole::Assistant
                    && e.status == Some(MessageStatus::Complete)
                    && !e
                        .parts
                        .iter()
                        .any(|part| matches!(part, zuse_doc::MessagePart::Error { .. }))
            });
        if completed {
            return Ok(());
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for the turn: {commands:?}"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
}

async fn send_first_message(data: &std::path::Path, user: &str) -> EngineCore {
    send_first_message_with(HarnessRegistry::new(), data, user, None).await
}

pub(crate) async fn send_first_message_with(
    registry: HarnessRegistry,
    data: &std::path::Path,
    user: &str,
    observer: Option<crate::execution_progress::Observer>,
) -> EngineCore {
    registry.register(Arc::new(AckHarness));
    let core = EngineCore::assemble(data, Arc::new(registry), HarnessId::Mock, None)
        .expect("engine core assembles");
    if let Some(observer) = observer {
        core.chat_runtime
            .set_execution_observer(observer)
            .expect("execution observer");
    }
    core.account.fixture_install(user);

    let client = zuse_rpc::memory_client(core.rpc_service());
    client
        .call(
            zuse_rpc::methods::MUTATE,
            serde_json::json!({
                "op": "createChat",
                "chatId": CHAT,
                "deviceId": core.device_id,
            }),
        )
        .await
        .expect("createChat");
    core.workspace
        .rename_chat(CHAT, "Pre-titled")
        .expect("rename chat");
    core.doc_host
        .queue_command(CHAT, run_payload())
        .expect("queue run");

    core
}

#[tokio::test(flavor = "multi_thread")]
async fn signed_in_local_chat_runs_for_any_account() {
    for user in ["alice", "bob"] {
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let core = send_first_message(&data, user).await;
        if let Err(refusal) = first_run(&core).await {
            panic!("the send was refused before the agent started: {refusal:?}");
        }
        assert!(
            !data.join("legacy-agent-account-owner.json").exists(),
            "no account claims this computer's agent logins"
        );
        core.shutdown().await;
    }
}

/// An owner file a preview build wrote for another account is ignored.
#[tokio::test(flavor = "multi_thread")]
async fn a_previous_login_owner_does_not_block_another_account() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("legacy-agent-account-owner.json"), "\"bob\"").unwrap();
    let core = send_first_message(&data, "alice").await;
    if let Err(refusal) = first_run(&core).await {
        panic!("the send was refused for another account's owner file: {refusal:?}");
    }
    core.shutdown().await;
}

/// Logins a preview build saved for the signed-in account are this
/// computer's again: the engine copies them into the device store, keeps the
/// original, and runs.
#[tokio::test(flavor = "multi_thread")]
async fn logins_saved_for_an_account_carry_over_to_this_computer() {
    use sha2::{Digest, Sha256};
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let digest = format!("{:x}", Sha256::digest(b"alice"));
    let saved = data
        .join("users")
        .join(digest)
        .join("provider-credentials")
        .join("data")
        .join("agent-accounts")
        .join("claude-code");
    std::fs::create_dir_all(&saved).unwrap();
    let slot = serde_json::json!({
        "id": "0123456789abcdef",
        "harness": "claude-code",
        "accountKey": "acct-preview",
        "profile": { "email": "preview@example.com", "authKind": "oauth" },
        "credentials": { "claudeAiOauth": { "accessToken": "t", "refreshToken": "r", "expiresAt": 1 } },
        "savedAt": 1,
    });
    std::fs::write(saved.join("0123456789abcdef.json"), slot.to_string()).unwrap();
    let core = send_first_message(&data, "alice").await;
    if let Err(refusal) = first_run(&core).await {
        panic!("the send was refused: {refusal:?}");
    }
    let device = data
        .join("agent-accounts")
        .join("claude-code")
        .join("0123456789abcdef.json");
    assert!(device.exists(), "the saved login is in the device store");
    assert!(
        saved.join("0123456789abcdef.json").exists(),
        "and still where it was"
    );
    core.shutdown().await;
}
