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
    send_first_message_observed(data, user, None).await
}

async fn send_first_message_observed(
    data: &std::path::Path,
    user: &str,
    observer: Option<crate::execution_progress::Observer>,
) -> EngineCore {
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(AckHarness));
    let core = EngineCore::assemble(data, Arc::new(registry), HarnessId::Mock, None)
        .expect("engine core assembles");
    if let Some(observer) = observer {
        core.chat_runtime
            .set_execution_observer(observer)
            .expect("execution observer");
    }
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
        refusal
            .as_deref()
            .is_some_and(|reason| reason.contains("belong to another Zuse account")),
        "refused for the login owner: {refusal:?}"
    );
    core.shutdown().await;
}

/// Save a login slot in `user`'s own store, as signing in to an agent for
/// that account does.
fn save_account_login(data: &std::path::Path, user: &str) {
    let slots = crate::AgentAccountsConfig::for_user(data, user)
        .data_dir
        .join("agent-accounts")
        .join("claude");
    std::fs::create_dir_all(&slots).unwrap();
    std::fs::write(slots.join("account-login.json"), "{}").unwrap();
}

/// An account that already saved its own logins runs with those: the
/// unclaimed device logins are neither claimed nor in the way.
#[tokio::test(flavor = "multi_thread")]
async fn signed_in_account_with_its_own_logins_runs_with_them() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    save_account_login(&data, "alice");
    let core = send_first_message(&data, "alice").await;
    if let Err(refusal) = first_run(&core).await {
        panic!("the send was refused although the account has logins: {refusal:?}");
    }
    assert!(
        !data.join("legacy-agent-account-owner.json").exists(),
        "the device logins stay unclaimed"
    );
    core.shutdown().await;
}

/// Device logins another account claimed are not this account's, but its own
/// saved logins still run.
#[tokio::test(flavor = "multi_thread")]
async fn own_logins_run_when_device_logins_belong_to_another_account() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("legacy-agent-account-owner.json"), "\"bob\"").unwrap();
    save_account_login(&data, "alice");
    let core = send_first_message(&data, "alice").await;
    if let Err(refusal) = first_run(&core).await {
        panic!("the send was refused although the account has logins: {refusal:?}");
    }
    assert_eq!(
        std::fs::read_to_string(data.join("legacy-agent-account-owner.json")).unwrap(),
        "\"bob\""
    );
    core.shutdown().await;
}

/// A refused turn must not leave the user's message unanswered: the
/// transcript gets an error entry carrying the refusal, the session ends
/// errored, and the turn reports as failed rather than outcome unknown.
#[tokio::test(flavor = "multi_thread")]
async fn refused_turn_shows_the_refusal_as_a_failed_turn() {
    use crate::execution_progress::State;
    use zuse_doc::MessagePart;
    use zuse_protocol::SessionStatus;

    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("legacy-agent-account-owner.json"), "\"bob\"").unwrap();
    let facts = Arc::new(std::sync::Mutex::new(Vec::new()));
    let observer: crate::execution_progress::Observer = {
        let facts = facts.clone();
        Arc::new(move |fact| {
            facts.lock().unwrap().push(fact.state);
            Ok(())
        })
    };
    let core = send_first_message_observed(&data, "alice", Some(observer)).await;
    first_run(&core)
        .await
        .expect_err("another account's device logins must not run");

    let entries = core
        .doc_host
        .open(CHAT)
        .unwrap()
        .doc()
        .read_entries()
        .unwrap();
    let shown = entries.iter().any(|entry| {
        entry.role == MessageRole::Assistant
            && entry.parts.iter().any(|part| {
                matches!(part, MessagePart::Error { message, .. }
                    if message.contains("Sign in to this agent for your account in Settings > Accounts"))
            })
    });
    assert!(shown, "the refusal is shown on the turn: {entries:?}");
    assert_eq!(
        core.sessions.session_status(CHAT).map(|s| s.status),
        Some(SessionStatus::Errored)
    );
    let facts = facts.lock().unwrap().clone();
    assert!(
        facts.iter().any(|state| matches!(state, State::Failed(_))),
        "the turn failed: {facts:?}"
    );
    assert!(
        !facts
            .iter()
            .any(|state| matches!(state, State::OutcomeUnknown(_))),
        "a refusal is never an unknown outcome: {facts:?}"
    );
    core.shutdown().await;
}
