//! A Stop pressed right after a message was sent stops its turn, wherever the
//! message is by then: on its way to the agent, or between the last look for a
//! Stop and the run being there to stop. It never hits a later attempt.

use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;

use zuse_doc::{SessionCommandEntry, SessionCommandPayload, SessionCommandStatus};
use zuse_engine::execution_progress::State;
use zuse_engine::{EngineCore, EngineProfile, HarnessRegistry};
use zuse_protocol::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SteeringMode,
};
use zuse_providers::{Harness, HarnessError, RunControls};

const CHAT: &str = "early-stop";

/// An agent whose turn completes at once. The engine asks it for its idle
/// window as the last thing before it registers a run, so the test can hold
/// the dispatch there.
struct Agent {
    prompts: Arc<Mutex<Vec<String>>>,
    hold: Mutex<Option<Hold>>,
}
/// Prompts that make the agent behave badly.
const NEVER_STARTS: &str = "never start";
const TALKS_ON: &str = "talk on after a Stop";
struct Hold {
    reached: mpsc::Sender<()>,
    go_on: mpsc::Receiver<()>,
}

#[async_trait]
impl Harness for Agent {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Agent"
    }
    fn supports_steering(&self) -> bool {
        true
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::StepBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[]
    }
    fn parked_idle_window(&self) -> Option<Duration> {
        let hold = self.hold.lock().unwrap().take();
        if let Some(hold) = hold {
            hold.reached.send(()).unwrap();
            hold.go_on.recv().unwrap();
        }
        None
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        self.prompts.lock().unwrap().push(request.prompt.clone());
        if request.prompt == NEVER_STARTS {
            std::future::pending::<()>().await;
        }
        if request.prompt == TALKS_ON {
            let text = |text: &str| Ok(AgentEvent::TextDelta { text: text.into() });
            let stop = controls.interrupt.clone();
            let rest =
                futures::stream::once(async move { stop.cancelled().await }).flat_map(move |()| {
                    futures::stream::iter([
                        text("the rest"),
                        Ok(AgentEvent::Done {
                            status: DoneStatus::Interrupted,
                            result: None,
                            error: None,
                            session_id: None,
                        }),
                    ])
                });
            return Ok(futures::stream::iter([text("the start")])
                .chain(rest)
                .boxed());
        }
        Ok(futures::stream::iter(vec![
            Ok(AgentEvent::SessionStarted {
                harness: HarnessId::Mock,
                model: "fixture".into(),
                tools: vec![],
                cwd: request.cwd,
                session_id: "agent-session".into(),
                assistant_message_id: uuid::Uuid::new_v4().to_string(),
            }),
            Ok(AgentEvent::TextDelta {
                text: "the whole answer".into(),
            }),
            Ok(AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: Some("agent-session".into()),
            }),
        ])
        .boxed())
    }
}

struct Rig {
    core: Arc<EngineCore>,
    agent: Arc<Agent>,
    facts: Arc<Mutex<Vec<(String, State)>>>,
    _dir: tempfile::TempDir,
}

async fn rig(hold: Option<Hold>) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let agent = Arc::new(Agent {
        prompts: Arc::default(),
        hold: Mutex::new(hold),
    });
    let registry = HarnessRegistry::new();
    registry.register(agent.clone());
    let profile =
        EngineProfile::legacy_personal(dir.path(), "owner").with_durable_command_commits();
    let core = Arc::new(
        EngineCore::assemble_with_profile(profile, Arc::new(registry), HarnessId::Mock, None)
            .unwrap(),
    );
    zuse_rpc::memory_client(core.rpc_service())
        .call(
            zuse_rpc::methods::MUTATE,
            serde_json::json!({
                "op": "createChat", "chatId": CHAT, "deviceId": core.device_id, "cwd": dir.path(),
                "config": {"harness": "mock", "model": "fixture", "sandbox": "workspace-write"},
            }),
        )
        .await
        .unwrap();
    // Pre-titled, so the titler never sends the agent a prompt of its own.
    core.workspace.rename_chat(CHAT, "Pre-titled").unwrap();
    let facts: Arc<Mutex<Vec<(String, State)>>> = Arc::default();
    let observed = facts.clone();
    core.chat_runtime
        .set_execution_observer(Arc::new(move |fact| {
            observed
                .lock()
                .unwrap()
                .push((fact.message_id.clone(), fact.state));
            Ok(())
        }))
        .unwrap();
    Rig {
        core,
        agent,
        facts,
        _dir: dir,
    }
}

impl Rig {
    async fn admit(&self, command: &str, message: &str, prompt: &str) {
        let entry = SessionCommandEntry {
            id: command.into(),
            payload: SessionCommandPayload::Run {
                message_id: message.into(),
                request: RunRequest {
                    plan: false,
                    mcp: None,
                    prompt: prompt.into(),
                    harness: Some(HarnessId::Mock),
                    model: Some("fixture".into()),
                    reasoning: None,
                    model_options: Default::default(),
                    cwd: std::env::temp_dir().to_string_lossy().into_owned(),
                    sandbox: SandboxLevel::WorkspaceWrite,
                    auto_approve: false,
                    attachments: Vec::new(),
                    resume: None,
                    worktree: None,
                },
            },
            issued_by: "cloud-mailbox:hmac-sha256:fixture".into(),
            issued_at: chrono::Utc::now().timestamp_millis(),
            based_on: None,
            expires_at: Some(9_007_199_254_740_991),
            status: SessionCommandStatus::Pending,
            resolution: None,
        };
        let runtime = &self.core.chat_runtime;
        runtime.admit(CHAT, entry, None).await.unwrap();
    }
    fn prompts(&self) -> Vec<String> {
        self.agent.prompts.lock().unwrap().clone()
    }
    /// Everything the chat shows.
    fn transcript(&self) -> String {
        let entries = self.core.doc_host.open(CHAT).unwrap();
        format!("{:?}", entries.writer().read_entries().unwrap())
    }
    /// Let the turn of `message` get as far as `until`, then stop it.
    async fn stop_once(&self, message: &str, until: impl Fn(&Self) -> bool) {
        tokio::time::timeout(Duration::from_secs(10), async {
            while !until(self) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the turn got that far");
        let stop = self.core.sessions.stop_admitted_message(CHAT, message);
        stop.await.unwrap();
    }
    /// How the turn of `message` ended, once it has.
    async fn ended(&self, message: &str) -> State {
        let over = || {
            let facts = self.facts.lock().unwrap();
            facts
                .iter()
                .find(|(id, state)| {
                    id == message && !matches!(state, State::Running | State::WaitingInput)
                })
                .map(|(_, state)| *state)
        };
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Some(state) = over() {
                    return state;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("the turn of {message} never ended"))
    }
}

/// The two steps held apart: the dispatch has looked for a Stop and found
/// none, the Stop looks for a run and finds none, then the run is registered.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_between_the_last_look_and_the_run_ends_the_turn() {
    let (reached, held) = mpsc::channel();
    let (release, go_on) = mpsc::channel();
    let rig = rig(Some(Hold { reached, go_on })).await;
    rig.core.chat_runtime.require_canonical_commands();
    rig.admit("run-1", "message-1", "write a long answer").await;
    let core = rig.core.clone();
    let drained = tokio::spawn(async move { core.chat_runtime.drain(CHAT).await });
    tokio::task::spawn_blocking(move || held.recv_timeout(Duration::from_secs(10)).unwrap())
        .await
        .unwrap();
    rig.core
        .sessions
        .stop_admitted_message(CHAT, "message-1")
        .await
        .unwrap();
    release.send(()).unwrap();
    assert_eq!(rig.ended("message-1").await, State::Cancelled);
    drained.await.unwrap().unwrap();
    assert!(rig.prompts().is_empty(), "the agent got a stopped message");

    // The next message runs as ever.
    rig.admit("run-2", "message-2", "next").await;
    rig.core.chat_runtime.drain(CHAT).await.unwrap();
    assert_eq!(rig.ended("message-2").await, State::Completed);
    assert_eq!(rig.prompts(), ["next"]);
    rig.core.shutdown().await;
}

/// A message cancelled on its way starts no run that could report its end:
/// the command itself says it was stopped. Without that the message stays
/// "working" for good.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_cancelled_on_its_way_ends_as_stopped() {
    let rig = rig(None).await;
    rig.core
        .sessions
        .cancel_sent_messages(CHAT, vec!["message-1".into()]);
    rig.admit("run-1", "message-1", "write a long answer").await;
    rig.core.chat_runtime.drain(CHAT).await.unwrap();
    assert_eq!(rig.ended("message-1").await, State::Cancelled);
    assert!(rig.prompts().is_empty());
    rig.core.shutdown().await;
}

/// A Stop is for one attempt: the same message tried again later runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_never_hits_a_later_attempt_at_its_message() {
    let rig = rig(None).await;
    let runtime = &rig.core.chat_runtime;
    runtime.require_canonical_commands();
    for stop in ["stop-1", "stop-2"] {
        runtime
            .bind_interrupt(CHAT, stop, Some(("run-1", "message-1")))
            .unwrap();
        rig.core
            .sessions
            .stop_admitted_message(CHAT, "message-1")
            .await
            .unwrap();
    }
    rig.admit("message-1:2", "message-1", "again").await;
    runtime.drain(CHAT).await.unwrap();
    assert_eq!(rig.ended("message-1").await, State::Completed);
    assert_eq!(rig.prompts(), ["again"]);
    rig.core.shutdown().await;
}

/// An agent that is still starting is not waited for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_ends_a_turn_whose_agent_never_gets_started() {
    let rig = rig(None).await;
    rig.admit("run-1", "message-1", NEVER_STARTS).await;
    rig.core.chat_runtime.drain(CHAT).await.unwrap();
    rig.stop_once("message-1", |rig| !rig.prompts().is_empty())
        .await;
    assert_eq!(rig.ended("message-1").await, State::Cancelled);
    let shown = rig.transcript();
    assert!(!shown.contains("Error"), "a Stop is no error: {shown}");

    rig.admit("run-2", "message-2", "next").await;
    rig.core.chat_runtime.drain(CHAT).await.unwrap();
    assert_eq!(rig.ended("message-2").await, State::Completed);
    rig.core.shutdown().await;
}

/// What an agent still says while it winds down is not shown.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_more_of_the_answer_appears_after_a_stop() {
    let rig = rig(None).await;
    rig.admit("run-1", "message-1", TALKS_ON).await;
    rig.core.chat_runtime.drain(CHAT).await.unwrap();
    rig.stop_once("message-1", |rig| rig.transcript().contains("the start"))
        .await;
    assert_eq!(rig.ended("message-1").await, State::Cancelled);
    let shown = rig.transcript();
    assert!(shown.contains("the start"), "{shown}");
    assert!(!shown.contains("the rest"), "{shown}");
    rig.core.shutdown().await;
}
