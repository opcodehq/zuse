//! A signed-in user's chat on this computer runs its agent. Upgrading from a
//! build without per-account device logins leaves no recorded owner for this
//! computer's agent logins; the first send must still start a turn instead
//! of being refused before any agent process is spawned.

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

const CHAT: &str = "signed-in-local-chat";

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
async fn first_run(core: &EngineCore) -> Result<(), Option<String>> {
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
        let completed = handle
            .doc()
            .read_entries()
            .unwrap_or_default()
            .iter()
            .any(|e| e.role == MessageRole::Assistant && e.status == Some(MessageStatus::Complete));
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
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(AckHarness));
    let core = EngineCore::assemble(data, Arc::new(registry), HarnessId::Mock, None)
        .expect("engine core assembles");
    // Signed in, as after upgrading: nobody has imported this computer's
    // agent logins yet.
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
async fn signed_in_new_local_chat_runs_without_a_device_login_import() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    let core = send_first_message(&data, "alice").await;
    if let Err(refusal) = first_run(&core).await {
        panic!("the send was refused before the agent started: {refusal:?}");
    }
    // The signed-in account now owns this computer's agent logins.
    assert_eq!(
        std::fs::read_to_string(data.join("legacy-agent-account-owner.json")).unwrap(),
        "\"alice\""
    );
    core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn agent_logins_claimed_by_another_account_stay_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("legacy-agent-account-owner.json"), "\"bob\"").unwrap();
    let core = send_first_message(&data, "alice").await;
    let refusal = first_run(&core)
        .await
        .expect_err("another account's device logins must not run");
    assert!(
        refusal.is_some_and(|reason| reason.contains("Import device credentials")),
        "refused for the login owner"
    );
    core.shutdown().await;
}
