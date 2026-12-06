//! Turn liveness on a cloud computer (production audit 2026-12-02: turns
//! stayed "running" for 4.9 h and 17.8 h with nothing watching them).
//!
//! The cloud runtime names a fallback stall window for agents that have none
//! of their own. Under test:
//! - a turn whose agent goes silent with nothing in flight ends Failed with
//!   the failure class `stalled`, reported to the execution observer;
//! - a long tool call is in flight: the turn outlives many windows, its run
//!   keeps proving it is alive (`run_alive_at`, the cloud heartbeat), and it
//!   completes normally;
//! - a turn that fails reports the class of its error, never its text.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;
use tokio::sync::mpsc;

use zuse_engine::execution_progress::{Fact, FailureReason, State};
use zuse_engine::{EngineCore, HarnessRegistry};
use zuse_protocol::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SessionStatus, SteeringMode, ToolCall,
};
use zuse_providers::{Harness, HarnessError, RunControls};

const CHAT: &str = "chat-liveness";
const MESSAGE: &str = "message-liveness";
/// The fallback stall window the test engine runs with.
const WINDOW_MS: u64 = 400;

fn run_request(prompt: &str) -> RunRequest {
    RunRequest {
        plan: false,
        mcp: None,
        prompt: prompt.into(),
        harness: None,
        model: None,
        reasoning: None,
        model_options: Default::default(),
        cwd: "/tmp".into(),
        sandbox: SandboxLevel::WorkspaceWrite,
        auto_approve: true,
        attachments: Vec::new(),
        worktree: None,
        resume: None,
    }
}

/// Feed-by-hand harness with a deterministic turn end and NO stall window
/// of its own, like most agents: only the cloud fallback can end its turn.
struct FeedHarness {
    main_prompt: String,
    feed: tokio::sync::Mutex<Option<mpsc::UnboundedReceiver<AgentEvent>>>,
}

#[async_trait]
impl Harness for FeedHarness {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Feed"
    }
    fn supports_steering(&self) -> bool {
        true
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::StepBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[ReasoningLevel::Medium]
    }
    fn deterministic_turn_end(&self) -> bool {
        true
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        _controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        if request.prompt != self.main_prompt {
            let events = vec![Ok(AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: None,
            })];
            return Ok(futures::stream::iter(events).boxed());
        }
        let feed = self
            .feed
            .lock()
            .await
            .take()
            .expect("FeedHarness serves the main dispatch once per test");
        Ok(futures::stream::unfold(feed, |mut rx| async move {
            rx.recv().await.map(|event| (Ok(event), rx))
        })
        .boxed())
    }
}

struct Rig {
    core: EngineCore,
    feed: mpsc::UnboundedSender<AgentEvent>,
    facts: Arc<Mutex<Vec<Fact>>>,
    _dir: tempfile::TempDir,
}

async fn start(prompt: &str) -> Rig {
    let (feed, rx) = mpsc::unbounded_channel();
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(FeedHarness {
        main_prompt: prompt.into(),
        feed: tokio::sync::Mutex::new(Some(rx)),
    }));
    let dir = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble(dir.path(), Arc::new(registry), HarnessId::Mock, None)
        .expect("engine core assembles");
    core.chat_runtime
        .set_turn_stall_fallback(Duration::from_millis(WINDOW_MS))
        .unwrap();
    let facts = Arc::new(Mutex::new(Vec::new()));
    let observed = facts.clone();
    core.chat_runtime
        .set_execution_observer(Arc::new(move |fact| {
            observed.lock().unwrap().push(fact.clone());
            Ok(())
        }))
        .unwrap();
    core.sessions
        .dispatch(
            CHAT,
            HarnessId::Mock,
            run_request(prompt),
            Some(MESSAGE.into()),
        )
        .await
        .expect("dispatch");
    feed.send(AgentEvent::SessionStarted {
        harness: HarnessId::Mock,
        model: "mock-1".into(),
        tools: vec![],
        cwd: "/tmp".into(),
        session_id: "hs-l".into(),
        assistant_message_id: "a-l".into(),
    })
    .unwrap();
    Rig {
        core,
        feed,
        facts,
        _dir: dir,
    }
}

impl Rig {
    fn status(&self) -> Option<SessionStatus> {
        self.core.sessions.session_status(CHAT).map(|s| s.status)
    }
    fn terminal(&self) -> Option<(State, Option<FailureReason>)> {
        self.facts
            .lock()
            .unwrap()
            .iter()
            .filter(|fact| fact.message_id == MESSAGE)
            .find(|fact| {
                matches!(
                    fact.state,
                    State::Completed | State::Failed | State::Cancelled | State::OutcomeUnknown
                )
            })
            .map(|fact| (fact.state, fact.reason))
    }
}

async fn wait_for<F>(mut predicate: F, what: &str)
where
    F: FnMut() -> bool,
{
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !predicate() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn a_silent_turn_ends_as_stalled_under_the_cloud_fallback_window() {
    let rig = start("make pr").await;
    rig.feed
        .send(AgentEvent::TextDelta {
            text: "Looking.".into(),
        })
        .unwrap();
    wait_for(
        || rig.status() == Some(SessionStatus::Working),
        "the turn to start",
    )
    .await;
    wait_for(|| rig.terminal().is_some(), "the stalled turn to end").await;
    assert_eq!(
        rig.terminal(),
        Some((State::Failed, Some(FailureReason::Stalled)))
    );
    wait_for(|| !rig.core.sessions.has_run(CHAT), "the run to be gone").await;
    assert_eq!(rig.core.chat_runtime.run_alive_at(CHAT), None);
    rig.core.chat_runtime.stop_runs().await;
}

#[tokio::test]
async fn a_long_tool_call_is_never_stalled_and_keeps_heartbeating() {
    let rig = start("run the slow build").await;
    rig.feed
        .send(AgentEvent::ToolCall {
            id: "tool-slow".into(),
            call: ToolCall::Exec {
                command: "cargo build --release".into(),
            },
        })
        .unwrap();
    wait_for(
        || rig.status() == Some(SessionStatus::Working),
        "the turn to start",
    )
    .await;
    let started = rig
        .core
        .chat_runtime
        .run_alive_at(CHAT)
        .expect("a live run");
    // Many stall windows of silence while the build runs.
    tokio::time::sleep(Duration::from_millis(WINDOW_MS * 5)).await;
    assert_eq!(rig.status(), Some(SessionStatus::Working));
    assert_eq!(rig.terminal(), None, "a long tool call is legitimate work");
    assert!(
        rig.core.chat_runtime.run_alive_at(CHAT).is_some(),
        "the run still proves it is alive, so the computer heartbeats"
    );
    // Build output is progress too.
    rig.feed
        .send(AgentEvent::ToolResult {
            id: "tool-slow".into(),
            is_error: false,
            output: None,
            diff: None,
        })
        .unwrap();
    wait_for(
        || {
            rig.core
                .chat_runtime
                .run_alive_at(CHAT)
                .is_some_and(|at| at > started)
        },
        "the tool result to refresh liveness",
    )
    .await;
    rig.feed
        .send(AgentEvent::Done {
            status: DoneStatus::Completed,
            result: None,
            error: None,
            session_id: Some("hs-l".into()),
        })
        .unwrap();
    wait_for(|| rig.terminal().is_some(), "the turn to complete").await;
    assert_eq!(rig.terminal(), Some((State::Completed, None)));
    rig.core.chat_runtime.stop_runs().await;
}

#[tokio::test]
async fn a_failed_turn_reports_its_class_not_its_text() {
    let rig = start("make pr").await;
    let error = "Selected model is at capacity. Please try a different model.";
    rig.feed
        .send(AgentEvent::Done {
            status: DoneStatus::Errored,
            result: None,
            error: Some(error.into()),
            session_id: Some("hs-l".into()),
        })
        .unwrap();
    wait_for(|| rig.terminal().is_some(), "the failed turn").await;
    assert_eq!(
        rig.terminal(),
        Some((State::Failed, Some(FailureReason::ModelCapacity)))
    );
    assert_eq!(FailureReason::ModelCapacity.as_str(), "model_capacity");
    rig.core.chat_runtime.stop_runs().await;
}
