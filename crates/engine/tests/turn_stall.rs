//! Model reconnects and stalled turns, mocked against a production cloud
//! chat (2026-11-24): after "make pr", Codex lost its model stream and
//! retried on its own ("Reconnecting... 2/5"). That retry notice landed in
//! the transcript as a red Error card above "Codex is working 6m 52s", which
//! read as a dead turn.
//!
//! Under test:
//! - a transient notice rides the session row (the working row's word) and
//!   never reaches the transcript; the next streamed event clears it;
//! - when retries run out the turn ends Errored with the failure shown once,
//!   and the session leaves Working so the composer takes the next message;
//! - a driver that names a stall window has its turn ended with a visible
//!   error after that long with no event and nothing in flight — while an
//!   open tool call or a stream of reconnect notices holds it off.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;
use tokio::sync::{Mutex, mpsc};

use zuse_doc::{MessagePart, MessageRole, SessionMessageEntry};
use zuse_engine::{EngineCore, HarnessRegistry};
use zuse_protocol::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel, Session,
    SessionStatus, SteeringMode,
};
use zuse_providers::{Harness, HarnessError, RunControls};

const CHAT: &str = "chat-stall";
/// The feed harness's stall window.
const STALL_MS: u64 = 400;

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

fn session_started() -> AgentEvent {
    AgentEvent::SessionStarted {
        harness: HarnessId::Mock,
        model: "mock-1".into(),
        tools: vec![],
        cwd: "/tmp".into(),
        session_id: "hs-s".into(),
        assistant_message_id: "a-s".into(),
    }
}

fn notice(t: &str) -> AgentEvent {
    AgentEvent::Notice {
        message: Some(t.into()),
    }
}

/// Feed-by-hand harness with a deterministic turn end (like the native Codex
/// driver) and a short stall window. The feed is served only to the test's
/// own dispatch (matched by prompt); the auto-titler gets an instantly
/// completed empty stream.
struct FeedHarness {
    main_prompt: String,
    feed: Mutex<Option<mpsc::UnboundedReceiver<AgentEvent>>>,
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
    fn stall_timeout(&self) -> Option<Duration> {
        Some(Duration::from_millis(STALL_MS))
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
    _dir: tempfile::TempDir,
}

async fn start(prompt: &str) -> Rig {
    let (feed, rx) = mpsc::unbounded_channel();
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(FeedHarness {
        main_prompt: prompt.into(),
        feed: Mutex::new(Some(rx)),
    }));
    let dir = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble(dir.path(), Arc::new(registry), HarnessId::Mock, None)
        .expect("engine core assembles");
    core.sessions
        .dispatch(CHAT, HarnessId::Mock, run_request(prompt), None)
        .await
        .expect("dispatch");
    Rig {
        core,
        feed,
        _dir: dir,
    }
}

fn session(core: &EngineCore) -> Option<Session> {
    core.sessions.session_status(CHAT)
}

fn status(core: &EngineCore) -> Option<SessionStatus> {
    session(core).map(|s| s.status)
}

fn notice_of(core: &EngineCore) -> Option<String> {
    session(core).and_then(|s| s.notice)
}

/// Tolerant read: a snapshot mid-segment-write may not deserialize yet.
fn entries(core: &EngineCore) -> Vec<SessionMessageEntry> {
    core.doc_host
        .open(CHAT)
        .ok()
        .and_then(|h| h.doc().read_entries().ok())
        .unwrap_or_default()
}

fn transcript_errors(core: &EngineCore) -> Vec<String> {
    entries(core)
        .into_iter()
        .filter(|e| e.role == MessageRole::Assistant)
        .flat_map(|e| e.parts)
        .filter_map(|p| match p {
            MessagePart::Error { message, .. } => Some(message),
            _ => None,
        })
        .collect()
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
async fn exhausted_retries_end_the_turn_with_one_error_and_free_the_composer() {
    let rig = start("make pr").await;
    rig.feed.send(session_started()).unwrap();
    for attempt in 1..=5 {
        rig.feed
            .send(notice(&format!("Reconnecting to the model… {attempt}/5")))
            .unwrap();
    }
    wait_for(
        || notice_of(&rig.core).as_deref() == Some("Reconnecting to the model… 5/5"),
        "the last retry notice",
    )
    .await;
    // Codex reports the final failure, then ends the turn with the same text.
    let failure = "stream disconnected before completion: idle timeout";
    rig.feed
        .send(AgentEvent::Error {
            message: failure.into(),
        })
        .unwrap();
    rig.feed
        .send(AgentEvent::Done {
            status: DoneStatus::Errored,
            result: None,
            error: Some(failure.into()),
            session_id: Some("hs-s".into()),
        })
        .unwrap();
    wait_for(
        || status(&rig.core) == Some(SessionStatus::Errored),
        "the turn to end Errored",
    )
    .await;
    assert_eq!(notice_of(&rig.core), None, "no notice outlives its turn");
    wait_for(
        || !transcript_errors(&rig.core).is_empty(),
        "the failure in the transcript",
    )
    .await;
    assert_eq!(transcript_errors(&rig.core), vec![failure.to_owned()]);
    // Nothing is running: a new message starts a new run.
    wait_for(|| !rig.core.sessions.has_run(CHAT), "the run to be gone").await;
    rig.core.chat_runtime.stop_runs().await;
}
