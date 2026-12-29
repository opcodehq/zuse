//! M2 end-to-end tests: doc-queued commands → host executor → harness stream →
//! journal + broadcast + folded doc entries, plus interrupt/recovery/idempotence
//! and the RPC surface over the in-memory transport.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;

use zuse_doc::{
    MessagePart, MessageRole, MessageStatus, SegmentWriter, SessionCommandEntry,
    SessionCommandPayload, SessionCommandStatus, SessionDoc, SessionMessageEntry,
};
use zuse_engine::{EngineCore, HarnessRegistry, RunJournal};
use zuse_protocol::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SessionStatus, SteeringMode, ToolCall,
};
use zuse_providers::mock::MockHarness;
use zuse_providers::{Harness, HarnessError, RunControls};
use zuse_sync::DocsStore;

const CHAT: &str = "chat-e2e";
const VIEWER: &str = "viewer-device";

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

fn done(status: DoneStatus) -> AgentEvent {
    AgentEvent::Done {
        status,
        result: None,
        error: None,
        session_id: Some("hs-1".into()),
    }
}

fn mock_script() -> Vec<AgentEvent> {
    vec![
        AgentEvent::SessionStarted {
            harness: HarnessId::Mock,
            model: "mock-1".into(),
            tools: vec![],
            cwd: "/tmp".into(),
            session_id: "hs-1".into(),
            assistant_message_id: "a-1".into(),
        },
        AgentEvent::TextDelta { text: "Hel".into() },
        AgentEvent::TextDelta { text: "lo".into() },
        AgentEvent::ToolCall {
            id: "tool-1".into(),
            call: ToolCall::WriteFile {
                path: "/tmp/x".into(),
                content: Some("SECRET".into()),
            },
        },
        AgentEvent::ToolResult {
            id: "tool-1".into(),
            is_error: false,
            output: None,
            diff: None,
        },
        done(DoneStatus::Completed),
    ]
}

/// Scripted harness with a per-event delay; optionally hangs after the script until its
/// interrupt token cancels, then ends with `Done{interrupted}`.
struct ScriptedHarness {
    script: Vec<AgentEvent>,
    step_delay: Duration,
    hang_until_interrupt: bool,
}

#[async_trait]
impl Harness for ScriptedHarness {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Scripted"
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
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        _request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let (tx, rx) = tokio::sync::mpsc::channel::<Result<AgentEvent, HarnessError>>(16);
        let script = self.script.clone();
        let delay = self.step_delay;
        let hang = self.hang_until_interrupt;
        let token = controls.interrupt.clone();
        tokio::spawn(async move {
            for event in script {
                if tx.send(Ok(event)).await.is_err() {
                    return;
                }
                tokio::time::sleep(delay).await;
            }
            if hang {
                token.cancelled().await;
                let _ = tx.send(Ok(done(DoneStatus::Interrupted))).await;
            }
        });
        Ok(futures::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|event| (event, rx))
        })
        .boxed())
    }
}

/// Two-run harness for interrupt isolation. Run B stays parked until the test
/// releases it, then records whether its own token was cancelled before it
/// completes. This makes a cross-chat cancellation observable even if B has
/// not yet had a chance to publish `Done` when A's interrupt returns.
struct InterruptIsolationHarness {
    release_b: Arc<tokio::sync::Notify>,
}

#[async_trait]
impl Harness for InterruptIsolationHarness {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Interrupt isolation"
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
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let (tx, rx) = tokio::sync::mpsc::channel::<Result<AgentEvent, HarnessError>>(8);
        let release_b = self.release_b.clone();
        let token = controls.interrupt.clone();
        tokio::spawn(async move {
            if tx
                .send(Ok(AgentEvent::TextDelta {
                    text: format!("{} started", request.prompt),
                }))
                .await
                .is_err()
            {
                return;
            }

            if request.prompt == "run-b" {
                release_b.notified().await;
                if token.is_cancelled() {
                    let _ = tx.send(Ok(done(DoneStatus::Interrupted))).await;
                } else {
                    let _ = tx
                        .send(Ok(AgentEvent::TextDelta {
                            text: "; completed independently".into(),
                        }))
                        .await;
                    let _ = tx.send(Ok(done(DoneStatus::Completed))).await;
                }
            } else {
                token.cancelled().await;
                let _ = tx.send(Ok(done(DoneStatus::Interrupted))).await;
            }
        });
        Ok(futures::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|event| (event, rx))
        })
        .boxed())
    }
}

fn registry_with(harness: Arc<dyn Harness>) -> Arc<HarnessRegistry> {
    let registry = HarnessRegistry::new();
    registry.register(harness);
    Arc::new(registry)
}

fn assemble(dir: &std::path::Path, harness: Arc<dyn Harness>) -> EngineCore {
    EngineCore::assemble(dir, registry_with(harness), HarnessId::Mock, None)
        .expect("engine core assembles")
}

#[tokio::test]
async fn update_deferred_steering_preserves_the_active_turn_and_queued_prompt() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct HoldsTurn {
        events: std::sync::Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<AgentEvent>>>,
        starts: AtomicUsize,
    }
    #[async_trait]
    impl Harness for HoldsTurn {
        fn id(&self) -> HarnessId {
            HarnessId::Mock
        }
        fn display_name(&self) -> &str {
            "Step-boundary fixture"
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
        async fn models(&self) -> Result<Vec<Model>, HarnessError> {
            Ok(vec![])
        }
        async fn run(
            &self,
            request: RunRequest,
            controls: RunControls,
        ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
            self.starts.fetch_add(1, Ordering::SeqCst);
            let events = self.events.lock().unwrap().take();
            if let Some(events) = events {
                Ok(
                    futures::stream::unfold((events, controls), |(mut rx, controls)| async move {
                        rx.recv().await.map(|event| (Ok(event), (rx, controls)))
                    })
                    .boxed(),
                )
            } else {
                MockHarness {
                    script: mock_script(),
                }
                .run(request, controls)
                .await
            }
        }
    }
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let harness = Arc::new(HoldsTurn {
        events: std::sync::Mutex::new(Some(rx)),
        starts: AtomicUsize::new(0),
    });
    let registry = registry_with(harness.clone());
    let dir = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble(dir.path(), registry.clone(), HarnessId::Mock, None).unwrap();
    let handle = core.doc_host.open(CHAT).unwrap();
    core.sessions
        .dispatch(
            CHAT,
            HarnessId::Mock,
            run_request("opening"),
            Some("opening".into()),
        )
        .await
        .unwrap();
    tx.send(mock_script()[0].clone()).unwrap();
    wait_for(
        || harness.starts.load(Ordering::SeqCst) == 1,
        "first turn starts",
    )
    .await;
    registry.begin_update(HarnessId::Mock);
    queue_as_viewer(
        handle.doc(),
        "deferred-steer",
        SessionCommandPayload::Steer {
            prompt: "follow up".into(),
            message_id: Some("follow-up".into()),
        },
    );
    wait_for(
        || {
            matches!(
                command_status(&core, "deferred-steer"),
                Some((SessionCommandStatus::Applied, _))
            )
        },
        "steer retained",
    )
    .await;
    assert_eq!(harness.starts.load(Ordering::SeqCst), 1);
    assert!(core.chat_runtime.turn_in_flight(CHAT));
    assert!(
        handle
            .doc()
            .read_queue()
            .unwrap()
            .iter()
            .any(|row| row.id == "follow-up")
    );
    assert!(
        !handle
            .doc()
            .read_entries()
            .unwrap()
            .iter()
            .any(|row| row.id == "follow-up")
    );
    // Explicit queued-row steering must also preserve the row and active turn.
    assert!(
        core.doc_host
            .send_queued_now(CHAT, "follow-up")
            .await
            .is_err()
    );
    assert!(
        handle
            .doc()
            .read_queue()
            .unwrap()
            .iter()
            .any(|row| row.id == "follow-up")
    );
    tx.send(done(DoneStatus::Completed)).unwrap();
    let installing = tokio::time::timeout(
        Duration::from_secs(2),
        registry.update_lease(HarnessId::Mock),
    )
    .await
    .unwrap();
    assert_eq!(harness.starts.load(Ordering::SeqCst), 1);
    drop(installing);
    registry.end_update(HarnessId::Mock);
    wait_for(
        || harness.starts.load(Ordering::SeqCst) == 2,
        "queued prompt runs after update",
    )
    .await;
    assert!(handle.doc().read_queue().unwrap().is_empty());
    core.shutdown().await;
}

/// Queue a command into the chat doc the way a REMOTE viewer device would: an immutable
/// pending entry appended under the viewer's device id (ledger rule 1).
fn queue_as_viewer(doc: &SessionDoc, id: &str, payload: SessionCommandPayload) {
    let now = chrono::Utc::now().timestamp_millis();
    let based_on =
        doc.read_entries()
            .expect("read entries")
            .last()
            .map(|m| zuse_doc::CommandBasedOn {
                turn_id: Some(m.id.clone()),
                frontier: None,
            });
    doc.queue_command(&SessionCommandEntry {
        id: id.into(),
        payload,
        issued_by: VIEWER.into(),
        issued_at: now,
        based_on,
        expires_at: None,
        status: SessionCommandStatus::Pending,
        resolution: None,
    })
    .expect("queue command");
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
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
}

fn entries(core: &EngineCore) -> Vec<SessionMessageEntry> {
    entries_for(core, CHAT)
}

fn entries_for(core: &EngineCore, chat_id: &str) -> Vec<SessionMessageEntry> {
    core.doc_host
        .open(chat_id)
        .expect("open chat")
        .doc()
        .read_entries()
        .expect("read entries")
}

/// Tolerant read for hot-polling predicates: a snapshot taken between a
/// segment writer's `push_container` and its field writes deserializes with
/// fields missing — treat that instant as "not yet" instead of panicking.
fn entries_now(core: &EngineCore) -> Vec<SessionMessageEntry> {
    core.doc_host
        .open(CHAT)
        .ok()
        .and_then(|h| h.doc().read_entries().ok())
        .unwrap_or_default()
}

fn command_status(core: &EngineCore, id: &str) -> Option<(SessionCommandStatus, Option<String>)> {
    core.doc_host
        .open(CHAT)
        .expect("open chat")
        .doc()
        .read_commands()
        .expect("read commands")
        .into_iter()
        .find(|c| c.id == id)
        .map(|c| (c.status, c.resolution))
}

#[tokio::test]
async fn queued_run_command_executes_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(
        dir.path(),
        Arc::new(MockHarness {
            script: mock_script(),
        }),
    );
    let handle = core.doc_host.open(CHAT).unwrap();

    // Live event subscription (journal replay + broadcast) before anything runs.
    let (replayed, mut live) = core.sessions.subscribe(CHAT, 0).unwrap();
    assert!(replayed.is_empty());

    // A viewer device queues the run command into the doc.
    queue_as_viewer(
        handle.doc(),
        "cmd-run-1",
        SessionCommandPayload::Run {
            request: run_request("do the thing"),
            message_id: "msg-user-1".into(),
        },
    );

    // The host executor picks it up, runs the harness, and the doc settles.
    wait_for(
        || {
            entries(&core).iter().any(|e| {
                e.role == MessageRole::Assistant && e.status == Some(MessageStatus::Complete)
            })
        },
        "assistant entry to complete",
    )
    .await;

    let all = entries(&core);
    assert_eq!(all.len(), 2, "user + assistant entries, got {all:#?}");
    // User entry carries the command's client-minted message id.
    assert_eq!(all[0].id, "msg-user-1");
    assert_eq!(all[0].role, MessageRole::User);
    // ... and is stamped with the agent that actually ran it (the mock
    // harness, no model pinned), with no previous agent on a first turn.
    assert_eq!(
        all[0].parts,
        vec![
            MessagePart::Text {
                id: "t0".into(),
                text: "do the thing".into()
            },
            MessagePart::AgentContext {
                id: "agent-context".into(),
                agent: zuse_model::AgentIdentity {
                    harness: HarnessId::Mock,
                    model: None,
                },
                previous_agent: None,
            },
        ]
    );
    // Assistant entry: folded parts — merged text, then the resolved tool call with the
    // render-parts privacy policy applied (WriteFile content stripped).
    let assistant = &all[1];
    assert_eq!(assistant.status, Some(MessageStatus::Complete));
    assert_eq!(assistant.parts.len(), 2);
    match &assistant.parts[0] {
        MessagePart::Text { text, .. } => assert_eq!(text, "Hello"),
        other => panic!("unexpected first part {other:?}"),
    }
    match &assistant.parts[1] {
        MessagePart::Tool {
            call,
            resolved,
            is_error,
            ..
        } => {
            assert!(*resolved);
            assert!(!*is_error);
            assert_eq!(
                call,
                &ToolCall::WriteFile {
                    path: "/tmp/x".into(),
                    content: None
                }
            );
        }
        other => panic!("unexpected second part {other:?}"),
    }

    // Command outcome written by the host (sole outcome writer).
    assert_eq!(
        command_status(&core, "cmd-run-1"),
        Some((SessionCommandStatus::Applied, None))
    );

    // Journal replay: the full script in order, terminal Done last.
    let replay = core.sessions.subscribe(CHAT, 0).unwrap().0;
    assert_eq!(replay.len(), mock_script().len());
    assert!(matches!(
        replay.last().map(|j| &j.event),
        Some(AgentEvent::Done {
            status: DoneStatus::Completed,
            ..
        })
    ));
    let seqs: Vec<u64> = replay.iter().map(|j| j.seq).collect();
    assert_eq!(seqs, (1..=mock_script().len() as u64).collect::<Vec<_>>());

    // The live broadcast delivered the same events.
    let mut broadcast_count = 0usize;
    while let Ok(event) = live.try_recv() {
        assert!(event.seq >= 1);
        broadcast_count += 1;
    }
    assert_eq!(broadcast_count, mock_script().len());

    // Final session status: Idle.
    assert_eq!(
        core.sessions.session_status(CHAT).map(|s| s.status),
        Some(SessionStatus::Idle)
    );
}

#[tokio::test]
async fn interrupt_stamps_streaming_entry_aborted() {
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(
        dir.path(),
        Arc::new(ScriptedHarness {
            script: vec![AgentEvent::TextDelta {
                text: "partial output".into(),
            }],
            step_delay: Duration::from_millis(5),
            hang_until_interrupt: true,
        }),
    );
    let handle = core.doc_host.open(CHAT).unwrap();
    queue_as_viewer(
        handle.doc(),
        "cmd-run-hang",
        SessionCommandPayload::Run {
            request: run_request("hang"),
            message_id: "m-1".into(),
        },
    );

    // Wait until the streaming entry is visibly in the doc, then interrupt via a
    // viewer-queued durable command (based_on = the streaming entry = current turn).
    wait_for(
        || {
            entries(&core)
                .iter()
                .any(|e| e.status == Some(MessageStatus::Streaming))
        },
        "streaming entry",
    )
    .await;
    queue_as_viewer(
        handle.doc(),
        "cmd-int-1",
        SessionCommandPayload::Interrupt {},
    );

    // The aborted stamp and the command's Applied status are separate writes;
    // wait for both rather than assuming their order.
    wait_for(
        || {
            entries(&core)
                .iter()
                .any(|e| e.status == Some(MessageStatus::Aborted))
                && command_status(&core, "cmd-int-1") == Some((SessionCommandStatus::Applied, None))
        },
        "aborted stamp and applied interrupt",
    )
    .await;

    let all = entries(&core);
    let assistant = all
        .iter()
        .find(|e| e.role == MessageRole::Assistant)
        .unwrap();
    assert_eq!(assistant.status, Some(MessageStatus::Aborted));
    match &assistant.parts[0] {
        MessagePart::Text { text, .. } => assert_eq!(text, "partial output"),
        other => panic!("unexpected part {other:?}"),
    }
    // Journal closed with a Done — nothing left to recover.
    let journal = RunJournal::open(dir.path().join("workspaces/local/local/journals")).unwrap();
    assert!(journal.stale_sessions().unwrap().is_empty());
    assert_eq!(
        core.sessions.session_status(CHAT).map(|s| s.status),
        Some(SessionStatus::Idle)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn interrupt_is_scoped_to_the_target_chat() {
    const CHAT_A: &str = "chat-interrupt-a";
    const CHAT_B: &str = "chat-interrupt-b";

    let dir = tempfile::tempdir().unwrap();
    let release_b = Arc::new(tokio::sync::Notify::new());
    let core = assemble(
        dir.path(),
        Arc::new(InterruptIsolationHarness {
            release_b: release_b.clone(),
        }),
    );

    for (chat_id, command_id, message_id, prompt) in [
        (CHAT_A, "cmd-run-a", "message-a", "run-a"),
        (CHAT_B, "cmd-run-b", "message-b", "run-b"),
    ] {
        let handle = core.doc_host.open(chat_id).unwrap();
        queue_as_viewer(
            handle.doc(),
            command_id,
            SessionCommandPayload::Run {
                request: run_request(prompt),
                message_id: message_id.into(),
            },
        );
    }

    wait_for(
        || {
            [CHAT_A, CHAT_B].into_iter().all(|chat_id| {
                core.sessions.session_status(chat_id).map(|s| s.status)
                    == Some(SessionStatus::Working)
                    && entries_for(&core, chat_id)
                        .iter()
                        .any(|entry| entry.status == Some(MessageStatus::Streaming))
            })
        },
        "both chats to be streaming",
    )
    .await;

    assert!(core.sessions.interrupt(CHAT_A).await.unwrap());
    assert_eq!(
        core.sessions.session_status(CHAT_A).map(|s| s.status),
        Some(SessionStatus::Idle)
    );
    assert!(
        entries_for(&core, CHAT_A)
            .iter()
            .any(|entry| entry.status == Some(MessageStatus::Aborted))
    );
    assert!(
        !core.sessions.interrupt(CHAT_A).await.unwrap(),
        "a settled chat must report that there is no live run to interrupt"
    );

    // B has not observed any completion signal yet. Release it through its
    // independent test control; it checks its own token before completing, so
    // a cancellation leaked from A cannot hide behind an early status read.
    assert_eq!(
        core.sessions.session_status(CHAT_B).map(|s| s.status),
        Some(SessionStatus::Working),
        "interrupting chat A must leave chat B running"
    );
    assert!(
        entries_for(&core, CHAT_B)
            .iter()
            .any(|entry| entry.status == Some(MessageStatus::Streaming))
    );
    release_b.notify_one();

    wait_for(
        || core.sessions.session_status(CHAT_B).map(|s| s.status) == Some(SessionStatus::Idle),
        "chat B to complete independently",
    )
    .await;

    let assistant_b = entries_for(&core, CHAT_B)
        .into_iter()
        .find(|entry| entry.role == MessageRole::Assistant)
        .expect("chat B assistant entry");
    assert_eq!(assistant_b.status, Some(MessageStatus::Complete));
    assert!(assistant_b.parts.iter().any(|part| {
        matches!(part, MessagePart::Text { text, .. } if text.contains("completed independently"))
    }));
}

/// A live turn with no steering mailbox. Hangs until interrupted, recording
/// whether that ever happened.
struct UnsteerableHarness {
    interrupted: Arc<std::sync::atomic::AtomicBool>,
}

#[async_trait]
impl Harness for UnsteerableHarness {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Unsteerable"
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
        _request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let (tx, rx) = tokio::sync::mpsc::channel::<Result<AgentEvent, HarnessError>>(8);
        let token = controls.interrupt.clone();
        let interrupted = self.interrupted.clone();
        tokio::spawn(async move {
            let _ = tx
                .send(Ok(AgentEvent::TextDelta {
                    text: "working".into(),
                }))
                .await;
            token.cancelled().await;
            interrupted.store(true, std::sync::atomic::Ordering::SeqCst);
            let _ = tx.send(Ok(done(DoneStatus::Interrupted))).await;
        });
        Ok(futures::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|event| (event, rx))
        })
        .boxed())
    }
}

/// Steering must never kill the turn it steers (a mobile steer used to reach
/// an interrupting dispatch — a Codex app-server takes its subagents down
/// with it). A live turn with no mailbox holds the steer for the boundary.
#[tokio::test]
async fn steer_into_unsteerable_live_turn_holds_instead_of_interrupting() {
    let dir = tempfile::tempdir().unwrap();
    let interrupted = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let core = assemble(
        dir.path(),
        Arc::new(UnsteerableHarness {
            interrupted: interrupted.clone(),
        }),
    );
    let handle = core.doc_host.open(CHAT).unwrap();

    queue_as_viewer(
        handle.doc(),
        "cmd-run-1",
        SessionCommandPayload::Run {
            request: run_request("first"),
            message_id: "m-1".into(),
        },
    );
    wait_for(
        || core.sessions.session_status(CHAT).map(|s| s.status) == Some(SessionStatus::Working),
        "turn running",
    )
    .await;

    queue_as_viewer(
        handle.doc(),
        "cmd-steer-1",
        SessionCommandPayload::Steer {
            prompt: "also do this".into(),
            message_id: Some("m-2".into()),
        },
    );
    wait_for(
        || {
            command_status(&core, "cmd-steer-1")
                .is_some_and(|(s, _)| s != SessionCommandStatus::Pending)
        },
        "steer resolved",
    )
    .await;
    let (status, resolution) = command_status(&core, "cmd-steer-1").unwrap();
    assert_eq!(status, SessionCommandStatus::Applied);
    assert_eq!(resolution.as_deref(), Some("held until the turn ends"));
    assert!(!interrupted.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(
        core.sessions.session_status(CHAT).map(|s| s.status),
        Some(SessionStatus::Working)
    );
    let queue = handle.doc().read_queue().unwrap();
    assert!(queue.iter().any(|q| q.id == "m-2"), "held on the queue");
    assert!(
        !entries(&core).iter().any(|e| e.id == "m-2"),
        "not in the transcript until delivered"
    );
}

#[tokio::test]
async fn processed_commands_are_skipped_on_redelivery() {
    let dir = tempfile::tempdir().unwrap();

    // Simulate a crash AFTER mark-processed but BEFORE execute/outcome: the ledger has
    // the id, the doc still says pending.
    {
        let store = DocsStore::open(dir.path().join("workspaces/local/local")).unwrap();
        assert!(store.mark_processed("cmd-crashed").unwrap());
    }

    let core = assemble(
        dir.path(),
        Arc::new(MockHarness {
            script: mock_script(),
        }),
    );
    let handle = core.doc_host.open(CHAT).unwrap();
    queue_as_viewer(
        handle.doc(),
        "cmd-crashed",
        SessionCommandPayload::Run {
            request: run_request("never again"),
            message_id: "m-x".into(),
        },
    );

    // Give the drain a moment: the command must not EXECUTE — no user entry,
    // no run. But it must not stay a forever-Pending ghost either (v0.2.12
    // swallowed-send: "Sending…" forever, retry a no-op): the dead-command
    // sweep terminalizes it as Rejected so the doc tells the truth and a
    // retry can mint a fresh attempt.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        entries(&core).is_empty(),
        "skipped command must not execute"
    );
    wait_for(
        || {
            matches!(
                command_status(&core, "cmd-crashed"),
                Some((SessionCommandStatus::Rejected, _))
            )
        },
        "crash-window command terminalized as Rejected",
    )
    .await;
    assert!(core.sessions.session_status(CHAT).is_none());

    // Direct ledger-evaluation check: re-evaluating a processed command = Skip.
    let store = DocsStore::open(dir.path().join("workspaces/local/local")).unwrap();
    let commands = handle.doc().read_commands().unwrap();
    let entry = commands.iter().find(|c| c.id == "cmd-crashed").unwrap();
    let is_processed = |id: &str| store.is_processed(id).unwrap_or(false);
    let never_past = |_: &str| false;
    let verdict = zuse_doc::evaluate_command(
        entry,
        &zuse_doc::EvaluationContext {
            is_processed: &is_processed,
            now_ms: chrono::Utc::now().timestamp_millis(),
            entries: &commands,
            current_turn_id: None,
            turn_is_past: &never_past,
        },
    );
    assert_eq!(verdict, zuse_doc::CommandDisposition::Skip);
}

#[tokio::test]
async fn recover_stale_journal_stamps_aborted_on_boot() {
    let dir = tempfile::tempdir().unwrap();
    let device_id = "dev-host-fixed";
    std::fs::create_dir_all(dir.path()).unwrap();
    std::fs::write(dir.path().join("device-id"), device_id).unwrap();

    // Craft the crash state: a journal without a terminal Done + a doc snapshot whose
    // assistant entry is still `streaming`.
    {
        let journal = RunJournal::open(dir.path().join("workspaces/local/local/journals")).unwrap();
        journal
            .append(
                CHAT,
                &AgentEvent::TextDelta {
                    text: "doomed".into(),
                },
            )
            .unwrap();

        let doc = SessionDoc::init(CHAT).unwrap();
        doc.push_message(&SessionMessageEntry {
            id: "m-user".into(),
            role: MessageRole::User,
            parts: vec![MessagePart::Text {
                id: "t0".into(),
                text: "hi".into(),
            }],
            created_at: 1,
            device_id: device_id.into(),
            status: Some(MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        })
        .unwrap();
        let mut writer = SegmentWriter::begin(&doc, "m-assist", device_id, 2).unwrap();
        writer
            .sync(&[MessagePart::Text {
                id: "t0".into(),
                text: "doomed".into(),
            }])
            .unwrap();
        // No finish — the "process" dies here with the entry still streaming.
        let store = DocsStore::open(dir.path().join("workspaces/local/local")).unwrap();
        store
            .save_snapshot(CHAT, &doc.export_snapshot().unwrap())
            .unwrap();
    }

    // Boot: EngineCore::assemble runs recover_stale.
    let core = assemble(
        dir.path(),
        Arc::new(MockHarness {
            script: mock_script(),
        }),
    );
    assert_eq!(core.device_id, device_id);

    let all = entries(&core);
    let assistant = all.iter().find(|e| e.id == "m-assist").unwrap();
    assert_eq!(assistant.status, Some(MessageStatus::Aborted));
    match &assistant.parts[0] {
        MessagePart::Text { text, .. } => assert_eq!(text, "doomed"),
        other => panic!("unexpected part {other:?}"),
    }

    // Journal closed with a synthetic Done{interrupted}; no longer stale.
    let journal = RunJournal::open(dir.path().join("workspaces/local/local/journals")).unwrap();
    assert!(journal.stale_sessions().unwrap().is_empty());
    let (_, last) = journal.last_event(CHAT).unwrap().unwrap();
    assert!(matches!(
        last,
        AgentEvent::Done {
            status: DoneStatus::Interrupted,
            ..
        }
    ));
    assert_eq!(
        core.sessions.session_status(CHAT).map(|s| s.status),
        Some(SessionStatus::Idle)
    );
}

/// Says 300 words, asks without waiting for the answer, and ends as `end`
/// says. All of it is there before the engine reads the first word, or, not
/// `at_once`, each comes when the engine has read the one before.
struct SaysThenAsks {
    end: End,
    at_once: bool,
}
#[derive(Clone, Copy, Debug)]
enum End {
    /// Once the question is answered.
    Answered,
    /// The turn ends right behind the question.
    Done,
    /// The agent is gone right behind the question.
    Gone,
}
#[async_trait]
impl Harness for SaysThenAsks {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Says then asks"
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::TurnBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        _request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let (end, at_once) = (self.end, self.at_once);
        let says = async move {
            let read = || async {
                if !at_once {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                }
            };
            for word in 0..300 {
                let text = format!("{word} ");
                tx.send(Ok(AgentEvent::TextDelta { text })).unwrap();
            }
            read().await;
            let answer = (controls.request_input)(vec![zuse_protocol::UserInputQuestion {
                approval_prompt: None,
                approval: None,
                id: "q1".into(),
                header: "Pick".into(),
                question: "Which one?".into(),
                options: vec!["a".into(), "b".into()],
                prefill: None,
                multiline: false,
                multi_select: false,
                takes_files: false,
            }]);
            read().await;
            if matches!(end, End::Done) {
                tx.send(Ok(done(DoneStatus::Completed))).unwrap();
            }
            let alive = (!matches!(end, End::Gone)).then_some(tx);
            // It holds the question open for as long as the run lives.
            tokio::spawn(async move {
                let _alive = alive;
                let _ = answer.await;
                controls.interrupt.cancelled().await;
            });
        };
        if at_once {
            says.await;
        } else {
            tokio::spawn(says);
        }
        Ok(futures::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|event| (event, rx))
        })
        .boxed())
    }
}

/// The question card reaches the engine beside the agent's stream. Where the
/// engine was busy while the agent finished its sentence and asked, the card
/// comes after the whole sentence (seen on 2026-12-24 as "Hi", the card,
/// ", I'm …"), and before the end of the turn, where one is there already.
/// It is as if the engine had read each in its time.
#[tokio::test]
async fn a_question_card_comes_after_all_the_agent_said_before_it() {
    let said: String = (0..300).map(|word| format!("{word} ")).collect();
    let mut wrong = vec![];
    for end in [End::Answered, End::Done, End::Gone] {
        for at_once in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let core = assemble(dir.path(), Arc::new(SaysThenAsks { end, at_once }));
            let handle = core.doc_host.open(CHAT).unwrap();
            queue_as_viewer(
                handle.doc(),
                "cmd-run-ask",
                SessionCommandPayload::Run {
                    request: run_request("ask me"),
                    message_id: "m-1".into(),
                },
            );
            let expected = match end {
                End::Answered => SessionStatus::AwaitingInput,
                End::Done => SessionStatus::Idle,
                End::Gone => SessionStatus::Errored,
            };
            let status = || core.sessions.session_status(CHAT).map(|s| s.status);
            let what = format!("{end:?}, at once: {at_once}");
            let said_all = || {
                let mut parts = entries(&core).into_iter().flat_map(|entry| entry.parts);
                parts.any(
                    |part| matches!(part, MessagePart::Text { text, .. } if text.contains(" 299 ")),
                )
            };
            wait_for(|| status() == Some(expected) && said_all(), &what).await;
            // The chat shows it a moment later.
            tokio::time::sleep(Duration::from_millis(500)).await;
            // What the agent said, and its card, open or closed.
            let parts = entries(&core).into_iter().flat_map(|entry| entry.parts);
            let shown = parts.filter_map(|part| match part {
                MessagePart::Text { text, .. } => Some(text),
                MessagePart::Input { resolved, .. } => Some(format!("| {resolved}")),
                _ => None,
            });
            let shown = shown.collect::<String>();
            // An open question ends with its turn, so an agent that wants the
            // answer keeps its turn open.
            let closed = !matches!(end, End::Answered);
            if !shown.ends_with(&format!("{said}| {closed}")) {
                let tail = shown.chars().rev().take(20).collect::<Vec<_>>();
                wrong.push((what, tail.into_iter().rev().collect::<String>()));
            }
            core.shutdown().await;
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[tokio::test]
async fn respond_input_resolves_pending_question() {
    // Harness that asks a question through RunControls and echoes the answer.
    struct AskingHarness;
    #[async_trait]
    impl Harness for AskingHarness {
        fn id(&self) -> HarnessId {
            HarnessId::Mock
        }
        fn display_name(&self) -> &str {
            "Asking"
        }
        fn supports_steering(&self) -> bool {
            false
        }
        fn steering_mode(&self) -> SteeringMode {
            SteeringMode::TurnBoundary
        }
        fn reasoning_levels(&self) -> &[ReasoningLevel] {
            &[]
        }
        async fn models(&self) -> Result<Vec<Model>, HarnessError> {
            Ok(vec![])
        }
        async fn run(
            &self,
            _request: RunRequest,
            controls: RunControls,
        ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
            let (tx, rx) = tokio::sync::mpsc::channel::<Result<AgentEvent, HarnessError>>(16);
            tokio::spawn(async move {
                let answers = (controls.request_input)(vec![zuse_protocol::UserInputQuestion {
                    approval_prompt: None,
                    approval: None,
                    id: "q1".into(),
                    header: "Pick".into(),
                    question: "Which one?".into(),
                    options: vec!["a".into(), "b".into()],
                    prefill: None,
                    multiline: false,
                    multi_select: false,
                    takes_files: false,
                }])
                .await
                .unwrap_or_default();
                let picked = answers
                    .first()
                    .and_then(|a| a.labels.first().cloned())
                    .unwrap_or_else(|| "none".into());
                let _ = tx
                    .send(Ok(AgentEvent::TextDelta {
                        text: format!("picked {picked}"),
                    }))
                    .await;
                let _ = tx.send(Ok(done(DoneStatus::Completed))).await;
            });
            Ok(futures::stream::unfold(rx, |mut rx| async move {
                rx.recv().await.map(|event| (event, rx))
            })
            .boxed())
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let core = assemble(dir.path(), Arc::new(AskingHarness));
    let handle = core.doc_host.open(CHAT).unwrap();
    queue_as_viewer(
        handle.doc(),
        "cmd-run-ask",
        SessionCommandPayload::Run {
            request: run_request("ask me"),
            message_id: "m-1".into(),
        },
    );

    // The input request surfaces: status AwaitingInput + an unresolved input part.
    wait_for(
        || {
            core.sessions.session_status(CHAT).map(|s| s.status)
                == Some(SessionStatus::AwaitingInput)
        },
        "awaiting input",
    )
    .await;
    wait_for(
        || {
            entries(&core).iter().any(|e| {
                e.parts.iter().any(|p| {
                    matches!(
                        p,
                        MessagePart::Input {
                            resolved: false,
                            ..
                        }
                    )
                })
            })
        },
        "input part in doc",
    )
    .await;

    // A viewer answers through the durable command queue.
    let request_id = entries(&core)
        .iter()
        .find_map(|e| {
            e.parts.iter().find_map(|p| match p {
                MessagePart::Input { request_id, .. } => Some(request_id.clone()),
                _ => None,
            })
        })
        .unwrap();
    // Released apps answer a clicked option with nothing. The agent never
    // gets that: the question is asked again at once, as a new card with why.
    queue_as_viewer(
        handle.doc(),
        "cmd-answer-empty",
        SessionCommandPayload::RespondInput {
            request_id: request_id.clone(),
            answers: vec![zuse_protocol::UserInputAnswer {
                question_id: "q1".into(),
                labels: vec!["".into()],
                attachments: Vec::new(),
            }],
        },
    );
    let open = || {
        entries(&core).iter().find_map(|e| {
            e.parts.iter().find_map(|p| match p {
                MessagePart::Input {
                    request_id,
                    questions,
                    resolved: false,
                    ..
                } => Some((request_id.clone(), questions[0].clone())),
                _ => None,
            })
        })
    };
    let first = request_id;
    wait_for(
        || open().is_some_and(|(id, _)| id != first),
        "the question to be asked again",
    )
    .await;
    let (request_id, question) = open().unwrap();
    assert!(question.question.starts_with("Which one?"));
    assert!(question.question.contains("Your answer arrived empty."));
    assert_eq!(question.options, ["a", "b"]);
    wait_for(
        || {
            core.sessions.session_status(CHAT).map(|s| s.status)
                == Some(SessionStatus::AwaitingInput)
        },
        "awaiting input again",
    )
    .await;
    queue_as_viewer(
        handle.doc(),
        "cmd-answer-1",
        SessionCommandPayload::RespondInput {
            request_id,
            answers: vec![zuse_protocol::UserInputAnswer {
                question_id: "q1".into(),
                labels: vec!["b".into()],
                attachments: Vec::new(),
            }],
        },
    );

    wait_for(
        || {
            entries_now(&core).iter().any(|e| {
                e.status == Some(MessageStatus::Complete)
                    && e.parts
                        .iter()
                        .any(|p| matches!(p, MessagePart::Text { text, .. } if text == "picked b"))
            })
        },
        "answered turn to complete",
    )
    .await;
    assert_eq!(
        command_status(&core, "cmd-answer-1"),
        Some((SessionCommandStatus::Applied, None))
    );
    // The input part is marked resolved in the doc.
    assert!(entries(&core).iter().any(|e| {
        e.parts
            .iter()
            .any(|p| matches!(p, MessagePart::Input { resolved: true, .. }))
    }));
    // The run task writes the Complete entry BEFORE settling the status row —
    // wait for the transition instead of asserting the instant in between.
    wait_for(
        || core.sessions.session_status(CHAT).map(|s| s.status) == Some(SessionStatus::Idle),
        "session to settle idle",
    )
    .await;
}

/// INVARIANT (2026-12-16: an unanswered Intern question kept a cloud computer
/// awake and every update blocked for 15 hours): a turn waiting for the
/// user's answer is not work. Nothing that waits for work (idle sleep, update
/// downloads, CLI installs) waits for it; only an idle boundary, which would
/// lose it, does (the runtime update carries it instead: chat_runtime.rs
/// `update_carries_a_question_and_its_answer_resumes_the_turn_once`). A
/// memory sleep keeps the question: the answer
/// that arrives while the computer sleeps applies on wake and the same turn
/// continues.
#[tokio::test(flavor = "multi_thread")]
async fn a_question_waiting_for_its_answer_is_not_work_and_survives_a_memory_sleep() {
    struct AskingHarness;
    #[async_trait]
    impl Harness for AskingHarness {
        fn id(&self) -> HarnessId {
            HarnessId::Mock
        }
        fn display_name(&self) -> &str {
            "Asking"
        }
        fn supports_steering(&self) -> bool {
            false
        }
        fn steering_mode(&self) -> SteeringMode {
            SteeringMode::TurnBoundary
        }
        fn reasoning_levels(&self) -> &[ReasoningLevel] {
            &[]
        }
        async fn models(&self) -> Result<Vec<Model>, HarnessError> {
            Ok(vec![])
        }
        async fn run(
            &self,
            _request: RunRequest,
            controls: RunControls,
        ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
            let (tx, rx) = tokio::sync::mpsc::channel::<Result<AgentEvent, HarnessError>>(16);
            tokio::spawn(async move {
                let answers = (controls.request_input)(vec![zuse_protocol::UserInputQuestion {
                    approval_prompt: None,
                    approval: None,
                    id: "q1".into(),
                    header: "Start".into(),
                    question: "Where should we start?".into(),
                    options: vec!["here".into(), "there".into()],
                    prefill: None,
                    multiline: false,
                    multi_select: false,
                    takes_files: false,
                }])
                .await
                .unwrap_or_default();
                let picked = answers
                    .first()
                    .and_then(|a| a.labels.first().cloned())
                    .unwrap_or_else(|| "none".into());
                let _ = tx
                    .send(Ok(AgentEvent::TextDelta {
                        text: format!("starting {picked}"),
                    }))
                    .await;
                let _ = tx.send(Ok(done(DoneStatus::Completed))).await;
            });
            Ok(futures::stream::unfold(rx, |mut rx| async move {
                rx.recv().await.map(|event| (event, rx))
            })
            .boxed())
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let core = assemble(dir.path(), Arc::new(AskingHarness));
    let handle = core.doc_host.open(CHAT).unwrap();
    queue_as_viewer(
        handle.doc(),
        "cmd-run-ask",
        SessionCommandPayload::Run {
            request: run_request("plan the work"),
            message_id: "m-1".into(),
        },
    );
    wait_for(
        || {
            core.sessions.session_status(CHAT).map(|s| s.status)
                == Some(SessionStatus::AwaitingInput)
        },
        "awaiting input",
    )
    .await;
    wait_for(
        || {
            entries_now(&core).iter().any(|e| {
                e.parts.iter().any(|p| {
                    matches!(
                        p,
                        MessagePart::Input {
                            resolved: false,
                            ..
                        }
                    )
                })
            })
        },
        "the question in the transcript",
    )
    .await;
    let runtime = &core.chat_runtime;
    // Not work: idle sleep, downloads and every agent's CLI install go on.
    assert!(!runtime.any_working(), "a waiting turn is not work");
    assert_eq!(runtime.latest_working_run_alive_at(), None);
    assert!(!runtime.agents_working(&[HarnessId::Mock]));
    // Asked for as the runtime asks: again while the chat worker's queue
    // drain, an admitted operation, is in flight for a moment.
    let mut adopt = None;
    wait_for(
        || {
            adopt = runtime.try_park_for_cli(&[HarnessId::Mock]);
            adopt.is_some()
        },
        "a waiting turn holds no CLI adoption, not even its own agent's",
    )
    .await;
    runtime.resume(adopt.unwrap()).unwrap();
    // Still a turn in flight: an idle boundary would lose it.
    assert!(runtime.turn_in_flight(CHAT));
    assert!(runtime.any_active());
    assert!(
        runtime.try_park_idle().is_none(),
        "an idle boundary waits for the answer"
    );

    // Memory sleep: the question and its resolver sleep with the computer.
    let parked = runtime
        .park()
        .await
        .expect("a waiting turn parks for sleep");
    assert_eq!(
        core.sessions.session_status(CHAT).map(|s| s.status),
        Some(SessionStatus::AwaitingInput),
        "sleep keeps the question pending"
    );
    let request_id = entries(&core)
        .iter()
        .find_map(|e| {
            e.parts.iter().find_map(|p| match p {
                MessagePart::Input {
                    request_id,
                    resolved: false,
                    ..
                } => Some(request_id.clone()),
                _ => None,
            })
        })
        .expect("the question stays open across sleep");
    // The answer arrives while the computer sleeps; it applies on wake.
    queue_as_viewer(
        handle.doc(),
        "cmd-answer",
        SessionCommandPayload::RespondInput {
            request_id,
            answers: vec![zuse_protocol::UserInputAnswer {
                question_id: "q1".into(),
                labels: vec!["here".into()],
                attachments: Vec::new(),
            }],
        },
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        core.sessions.session_status(CHAT).map(|s| s.status),
        Some(SessionStatus::AwaitingInput),
        "nothing runs while asleep"
    );
    runtime.resume(parked).unwrap();
    wait_for(
        || {
            entries_now(&core).iter().any(|e| {
                e.status == Some(MessageStatus::Complete)
                    && e.parts.iter().any(
                        |p| matches!(p, MessagePart::Text { text, .. } if text == "starting here"),
                    )
            })
        },
        "the same turn to continue with the answer",
    )
    .await;
    assert_eq!(
        command_status(&core, "cmd-answer"),
        Some((SessionCommandStatus::Applied, None)),
        "answered by the live resolver, not as a new turn"
    );
}

/// Resilience: a RespondInput whose id matches no pending request is REJECTED
/// with a resolution (never silently dropped), the question stays live (the
/// panel persists), and a subsequent correct answer still resumes the run —
/// a wrong answer can never brick the session.
#[tokio::test(flavor = "multi_thread")]
async fn wrong_id_respond_is_rejected_and_correct_answer_still_resumes() {
    struct AskingHarness;
    #[async_trait]
    impl Harness for AskingHarness {
        fn id(&self) -> HarnessId {
            HarnessId::Mock
        }
        fn display_name(&self) -> &str {
            "Asking"
        }
        fn supports_steering(&self) -> bool {
            false
        }
        fn steering_mode(&self) -> SteeringMode {
            SteeringMode::TurnBoundary
        }
        fn reasoning_levels(&self) -> &[ReasoningLevel] {
            &[]
        }
        async fn models(&self) -> Result<Vec<Model>, HarnessError> {
            Ok(vec![])
        }
        async fn run(
            &self,
            _request: RunRequest,
            controls: RunControls,
        ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
            let (tx, rx) = tokio::sync::mpsc::channel::<Result<AgentEvent, HarnessError>>(16);
            tokio::spawn(async move {
                let answers = (controls.request_input)(vec![zuse_protocol::UserInputQuestion {
                    approval_prompt: None,
                    approval: None,
                    id: "q1".into(),
                    header: "Pick".into(),
                    question: "Which one?".into(),
                    options: vec!["a".into(), "b".into()],
                    prefill: None,
                    multiline: false,
                    multi_select: false,
                    takes_files: false,
                }])
                .await
                .unwrap_or_default();
                let picked = answers
                    .first()
                    .and_then(|a| a.labels.first().cloned())
                    .unwrap_or_else(|| "none".into());
                let _ = tx
                    .send(Ok(AgentEvent::TextDelta {
                        text: format!("picked {picked}"),
                    }))
                    .await;
                let _ = tx.send(Ok(done(DoneStatus::Completed))).await;
            });
            Ok(futures::stream::unfold(rx, |mut rx| async move {
                rx.recv().await.map(|event| (event, rx))
            })
            .boxed())
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let core = assemble(dir.path(), Arc::new(AskingHarness));
    let handle = core.doc_host.open(CHAT).unwrap();
    queue_as_viewer(
        handle.doc(),
        "cmd-run-wrong",
        SessionCommandPayload::Run {
            request: run_request("ask me"),
            message_id: "m-1".into(),
        },
    );
    wait_for(
        || {
            core.sessions.session_status(CHAT).map(|s| s.status)
                == Some(SessionStatus::AwaitingInput)
        },
        "awaiting input",
    )
    .await;
    wait_for(
        || {
            entries_now(&core).iter().any(|e| {
                e.parts.iter().any(|p| {
                    matches!(
                        p,
                        MessagePart::Input {
                            resolved: false,
                            ..
                        }
                    )
                })
            })
        },
        "input part in doc",
    )
    .await;

    // A wrong-id answer: rejected with a resolution, question still live.
    queue_as_viewer(
        handle.doc(),
        "cmd-answer-bogus",
        SessionCommandPayload::RespondInput {
            request_id: "bogus-id".into(),
            answers: vec![zuse_protocol::UserInputAnswer {
                question_id: "q1".into(),
                labels: vec!["a".into()],
                attachments: Vec::new(),
            }],
        },
    );
    wait_for(
        || {
            command_status(&core, "cmd-answer-bogus")
                .is_some_and(|(s, _)| s != SessionCommandStatus::Pending)
        },
        "bogus answer processed",
    )
    .await;
    assert_eq!(
        command_status(&core, "cmd-answer-bogus"),
        Some((
            SessionCommandStatus::Rejected,
            Some("no pending input request".into())
        ))
    );
    // The run is still waiting and the part is still unresolved — the
    // QuestionPanel keeps presenting the real request.
    assert_eq!(
        core.sessions.session_status(CHAT).map(|s| s.status),
        Some(SessionStatus::AwaitingInput)
    );
    let request_id = entries(&core)
        .iter()
        .find_map(|e| {
            e.parts.iter().find_map(|p| match p {
                MessagePart::Input {
                    request_id,
                    resolved: false,
                    ..
                } => Some(request_id.clone()),
                _ => None,
            })
        })
        .expect("question still live after rejected answer");

    // The correct answer still resumes and completes the run.
    queue_as_viewer(
        handle.doc(),
        "cmd-answer-right",
        SessionCommandPayload::RespondInput {
            request_id,
            answers: vec![zuse_protocol::UserInputAnswer {
                question_id: "q1".into(),
                labels: vec!["b".into()],
                attachments: Vec::new(),
            }],
        },
    );
    wait_for(
        || {
            entries_now(&core).iter().any(|e| {
                e.status == Some(MessageStatus::Complete)
                    && e.parts
                        .iter()
                        .any(|p| matches!(p, MessagePart::Text { text, .. } if text == "picked b"))
            })
        },
        "answered turn to complete",
    )
    .await;
    // The document is finalized before the session publishes its terminal status.
    wait_for(
        || core.sessions.session_status(CHAT).map(|s| s.status) == Some(SessionStatus::Idle),
        "answered session to become idle",
    )
    .await;
    assert_eq!(
        core.sessions.session_status(CHAT).map(|s| s.status),
        Some(SessionStatus::Idle)
    );
}

/// Resilience: interrupting a run that is BLOCKED on a question unparks the
/// harness immediately (the pending resolver is failed with empty answers),
/// the entry settles `aborted`, the chip flips terminal (never dangles
/// unresolved), and the next run works — a blocked question can never brick
/// the session.
#[tokio::test(flavor = "multi_thread")]
async fn interrupt_unblocks_a_run_awaiting_input() {
    struct BlockingHarness;
    #[async_trait]
    impl Harness for BlockingHarness {
        fn id(&self) -> HarnessId {
            HarnessId::Mock
        }
        fn display_name(&self) -> &str {
            "Blocking"
        }
        fn supports_steering(&self) -> bool {
            false
        }
        fn steering_mode(&self) -> SteeringMode {
            SteeringMode::TurnBoundary
        }
        fn reasoning_levels(&self) -> &[ReasoningLevel] {
            &[]
        }
        async fn models(&self) -> Result<Vec<Model>, HarnessError> {
            Ok(vec![])
        }
        async fn run(
            &self,
            request: RunRequest,
            controls: RunControls,
        ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
            let (tx, rx) = tokio::sync::mpsc::channel::<Result<AgentEvent, HarnessError>>(16);
            // The interrupted run never reported a provider session, so the
            // next turn starts a fresh one and the engine puts the prior
            // transcript in front of the user's text.
            if request.prompt.ends_with("second run") {
                assert!(
                    request.prompt.contains("ask and block"),
                    "fresh session after the abort must carry the earlier turn: {}",
                    request.prompt
                );
                // The post-interrupt turn: completes immediately.
                tokio::spawn(async move {
                    let _ = tx
                        .send(Ok(AgentEvent::TextDelta {
                            text: "second done".into(),
                        }))
                        .await;
                    let _ = tx.send(Ok(done(DoneStatus::Completed))).await;
                });
            } else {
                let interrupt = controls.interrupt.clone();
                tokio::spawn(async move {
                    // Blocks on the question; an interrupt fails the resolver
                    // (empty answers) and cancels the token — like a real CLI
                    // being torn down, the stream then ends WITHOUT a Done.
                    let _ = (controls.request_input)(vec![zuse_protocol::UserInputQuestion {
                        approval_prompt: None,
                        approval: None,
                        id: "q1".into(),
                        header: "Pick".into(),
                        question: "Which one?".into(),
                        options: vec!["a".into(), "b".into()],
                        prefill: None,
                        multiline: false,
                        multi_select: false,
                        takes_files: false,
                    }])
                    .await;
                    interrupt.cancelled().await;
                    drop(tx);
                });
            }
            Ok(futures::stream::unfold(rx, |mut rx| async move {
                rx.recv().await.map(|event| (event, rx))
            })
            .boxed())
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let core = assemble(dir.path(), Arc::new(BlockingHarness));
    let handle = core.doc_host.open(CHAT).unwrap();
    queue_as_viewer(
        handle.doc(),
        "cmd-run-block",
        SessionCommandPayload::Run {
            request: run_request("ask and block"),
            message_id: "m-1".into(),
        },
    );
    wait_for(
        || {
            core.sessions.session_status(CHAT).map(|s| s.status)
                == Some(SessionStatus::AwaitingInput)
        },
        "awaiting input",
    )
    .await;
    wait_for(
        || {
            entries_now(&core).iter().any(|e| {
                e.parts.iter().any(|p| {
                    matches!(
                        p,
                        MessagePart::Input {
                            resolved: false,
                            ..
                        }
                    )
                })
            })
        },
        "input part in doc",
    )
    .await;

    // Interrupt while blocked: settles promptly (well under the 3s grace —
    // the unparked resolver lets the harness wind down on its own).
    let start = std::time::Instant::now();
    core.sessions.interrupt(CHAT).await.unwrap();
    assert!(
        start.elapsed() < std::time::Duration::from_secs(3),
        "interrupt settled via the unparked resolver, not the grace timeout"
    );
    wait_for(
        || {
            entries_now(&core)
                .iter()
                .any(|e| e.status == Some(MessageStatus::Aborted))
        },
        "entry stamped aborted",
    )
    .await;
    // The chip is terminal — no dangling unresolved question survives the run.
    assert!(entries(&core).iter().all(|e| {
        e.parts.iter().all(|p| {
            !matches!(
                p,
                MessagePart::Input {
                    resolved: false,
                    ..
                }
            )
        })
    }));

    // And the session is usable: the next run completes.
    queue_as_viewer(
        handle.doc(),
        "cmd-run-second",
        SessionCommandPayload::Run {
            request: run_request("second run"),
            message_id: "m-2".into(),
        },
    );
    wait_for(
        || {
            entries_now(&core).iter().any(|e| {
                e.status == Some(MessageStatus::Complete)
                    && e.parts.iter().any(
                        |p| matches!(p, MessagePart::Text { text, .. } if text == "second done"),
                    )
            })
        },
        "second run to complete",
    )
    .await;
}

// ---------------------------------------------------------------------------
// Attachments (round 17): chunked upload → durable path → Run carrying both
// the prompt-embedded refs (the persisted transport) and the staged paths.
// ---------------------------------------------------------------------------

/// Delegates to a scripted mock but records every RunRequest the engine hands
/// over (the chat run AND the auto-title run share the harness) — proves
/// `attachments` survives doc-queue → executor → harness.
struct CapturingHarness {
    script: Vec<AgentEvent>,
    seen: Arc<std::sync::Mutex<Vec<RunRequest>>>,
}

#[async_trait]
impl Harness for CapturingHarness {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Capturing"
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
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        self.seen.lock().unwrap().push(request.clone());
        MockHarness {
            script: self.script.clone(),
        }
        .run(request, controls)
        .await
    }
}

#[tokio::test]
async fn attachment_upload_then_run_threads_refs_and_paths() {
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD;
    let dir = tempfile::tempdir().unwrap();
    let seen: Arc<std::sync::Mutex<Vec<RunRequest>>> = Default::default();
    let core = assemble(
        dir.path(),
        Arc::new(CapturingHarness {
            script: mock_script(),
            seen: seen.clone(),
        }),
    );
    let client = zuse_rpc::memory_client(core.rpc_service());

    // Chunked upload exactly as the composer sends it: base64 split across
    // positional UploadChunk slots, then UploadCommit → the durable path.
    let payload: Vec<u8> = (0..=255u8).cycle().take(9_001).collect();
    let encoded = b64.encode(&payload);
    let (first, second) = encoded.split_at(encoded.len() / 2);
    for (seq, data) in [(0, first), (1, second)] {
        client
            .call(
                zuse_rpc::methods::UPLOAD_CHUNK,
                serde_json::json!({ "uploadId": "e2e-att", "seq": seq, "data": data }),
            )
            .await
            .expect("UploadChunk");
    }
    let committed = client
        .call(
            zuse_rpc::methods::UPLOAD_COMMIT,
            serde_json::json!({ "uploadId": "e2e-att", "fileName": "red.png" }),
        )
        .await
        .expect("UploadCommit");
    let path = committed["path"].as_str().expect("path").to_string();
    assert_eq!(
        std::fs::read(&path).expect("durable upload file"),
        payload,
        "committed file holds the exact reassembled bytes"
    );

    // Run with the zuse `withAttachments` transport: refs embedded in the
    // prompt text (this is what persists), paths on the additive field.
    let prompt = format!(
        "what color is this?\n\nAttached images (local files — open them to view):\n- {path}"
    );
    let mut request = run_request(&prompt);
    request.attachments = vec![path.clone()];
    let handle = core.doc_host.open(CHAT).unwrap();
    queue_as_viewer(
        handle.doc(),
        "cmd-att-1",
        SessionCommandPayload::Run {
            request,
            message_id: "msg-att-1".into(),
        },
    );
    wait_for(
        || {
            entries_now(&core).iter().any(|e| {
                e.role == MessageRole::Assistant && e.status == Some(MessageStatus::Complete)
            })
        },
        "assistant entry to complete",
    )
    .await;

    // Doc user entry: the message text carries the refs verbatim (render-back
    // parses them into thumbnails).
    let all = entries(&core);
    assert_eq!(all[0].id, "msg-att-1");
    assert_eq!(all[0].role, MessageRole::User);
    match &all[0].parts[0] {
        MessagePart::Text { text, .. } => {
            assert!(text.contains("Attached images (local files"));
            assert!(text.contains(&path));
        }
        other => panic!("unexpected user part {other:?}"),
    }

    // The harness saw the staged paths on the request itself (the chat run —
    // NOT the auto-title run, which fires at dispatch now, embeds the user
    // prompt in its wrapper, and legitimately carries no attachments).
    let requests = seen.lock().unwrap().clone();
    let chat_run = requests
        .iter()
        .find(|r| r.prompt.contains("what color is this?") && !r.prompt.contains("word title"))
        .expect("chat run reached the harness");
    assert_eq!(chat_run.attachments, vec![path.clone()]);
    assert!(chat_run.prompt.contains(&path));

    // Read-back over the same RPC surface the transcript uses.
    let chunk = client
        .call(
            zuse_rpc::methods::READ_ATTACHMENT_CHUNK,
            serde_json::json!({ "path": path, "offset": 0 }),
        )
        .await
        .expect("ReadAttachmentChunk");
    assert_eq!(chunk["mimeType"], "image/png");
    assert_eq!(chunk["name"], "e2e-att-red.png");
}

// ---------------------------------------------------------------------------
// Liveness heartbeats: empty reasoning deltas keep the session fresh but
// never reach the journal (redacted thinking + tool-input-generation noise).
// ---------------------------------------------------------------------------

/// A harness that fails before streaming (an OpenCode server that never
/// booted) must leave its reason in the transcript, not only a bare
/// "Run failed" status, and its turn must end: a failure the harness says
/// ran nothing ends failed (ROLL-12: the conversation moves on and the message
/// can be sent again; a cloud first message stayed "Running" otherwise), any
/// other start failure ends with an unknown outcome.
#[tokio::test(flavor = "multi_thread")]
async fn start_failure_lands_in_the_transcript() {
    use zuse_engine::execution_progress::{FailureClass, State};
    struct FailsToStart(bool);
    #[async_trait]
    impl Harness for FailsToStart {
        fn id(&self) -> HarnessId {
            HarnessId::Mock
        }
        fn display_name(&self) -> &str {
            "FailsToStart"
        }
        fn supports_steering(&self) -> bool {
            false
        }
        fn steering_mode(&self) -> SteeringMode {
            SteeringMode::TurnBoundary
        }
        fn reasoning_levels(&self) -> &[ReasoningLevel] {
            &[]
        }
        async fn models(&self) -> Result<Vec<Model>, HarnessError> {
            Ok(vec![])
        }
        async fn run(
            &self,
            _request: RunRequest,
            _controls: RunControls,
        ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
            Err(if self.0 {
                HarnessError::NotStarted("server never booted".into())
            } else {
                HarnessError::Protocol("server never booted".into())
            })
        }
    }

    for (not_started, end) in [
        (true, State::Failed(FailureClass::NotStarted)),
        (false, State::OutcomeUnknown(FailureClass::Unknown)),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let core = assemble(dir.path(), Arc::new(FailsToStart(not_started)));
        let facts = Arc::new(std::sync::Mutex::new(Vec::new()));
        let observed = facts.clone();
        core.chat_runtime
            .set_execution_observer(Arc::new(move |fact| {
                observed.lock().unwrap().push(fact.state);
                Ok(())
            }))
            .unwrap();
        let handle = core.doc_host.open(CHAT).unwrap();
        queue_as_viewer(
            handle.doc(),
            "cmd-run-fails",
            SessionCommandPayload::Run {
                request: run_request("hello"),
                message_id: "m-1".into(),
            },
        );
        wait_for(
            || core.sessions.session_status(CHAT).map(|s| s.status) == Some(SessionStatus::Errored),
            "errored",
        )
        .await;
        let entries = entries_now(&core);
        let assistant = entries
            .iter()
            .find(|e| e.role == MessageRole::Assistant)
            .expect("assistant entry for the failed start");
        assert_eq!(assistant.status, Some(MessageStatus::Complete));
        assert!(matches!(
            assistant.parts.as_slice(),
            [MessagePart::Error { message, .. }] if message.contains("server never booted")
        ));
        wait_for(
            || facts.lock().unwrap().last() == Some(&end),
            "terminal execution fact",
        )
        .await;
        core.chat_runtime.stop_runs().await;
    }
}

#[tokio::test]
async fn private_secret_submission_never_enters_durable_chat_data() {
    private_submission_privacy(false).await;
}

async fn private_submission_privacy(command: bool) {
    use serde_json::json;
    use zuse_rpc::methods;
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(
        dir.path(),
        Arc::new(ScriptedHarness {
            script: vec![mock_script()[0].clone()],
            step_delay: Duration::ZERO,
            hang_until_interrupt: true,
        }),
    );
    let _handle = core.doc_host.open(CHAT).unwrap();
    core.sessions
        .dispatch(
            CHAT,
            HarnessId::Mock,
            run_request("private operation"),
            Some("private-run".into()),
        )
        .await
        .unwrap();
    wait_for(|| core.chat_runtime.turn_in_flight(CHAT), "active turn").await;
    let client = Arc::new(zuse_rpc::memory_client(core.rpc_service()));
    let operation_client = client.clone();
    let operation_input = if command {
        json!({"mode":"command", "label":"CLI token", "reason":"Authenticate test CLI",
            "program":"/bin/sh", "args":["-c", "cat; printf '%s' done > completed"],
            "cwd":dir.path(), "delivery":"stdin"})
    } else {
        json!({"label":"API token","reason":"Check account access","method":"GET","url":"https://api.github.com/user"})
    };
    let operation = tokio::spawn(async move {
        operation_client
            .call(
                methods::REQUEST_PRIVATE_OPERATION,
                json!({"chatId":CHAT,"operation":operation_input}),
            )
            .await
    });
    wait_for(
        || {
            entries_now(&core).iter().any(|e| {
                e.parts.iter().any(|p| {
                    matches!(
                        p,
                        MessagePart::Input {
                            resolved: false,
                            ..
                        }
                    )
                })
            })
        },
        "private card",
    )
    .await;
    let (request_id, question_id) = entries(&core)
        .iter()
        .find_map(|e| {
            e.parts.iter().find_map(|p| match p {
                MessagePart::Input {
                    request_id,
                    questions,
                    resolved: false,
                    ..
                } => Some((request_id.clone(), questions[0].id.clone())),
                _ => None,
            })
        })
        .unwrap();
    let secret_id = question_id.strip_prefix("private-secret:").unwrap();
    let sentinel = "private-e2e-sentinel-token\ninvalid-header";
    // Ordinary answers must be rejected before a durable command is created.
    assert!(client.call(methods::QUEUE_COMMAND,json!({"chatId":CHAT,"command":{"kind":"respondInput","requestId":request_id,"answers":[{"questionId":question_id,"labels":[sentinel]}]}})).await.is_err());
    assert!(client.call(methods::SUBMIT_PRIVATE_SECRET,json!({"chatId":CHAT,"requestId":"wrong-request","secretId":secret_id,"value":sentinel})).await.is_err());
    client
        .call(
            methods::SUBMIT_PRIVATE_SECRET,
            json!({"chatId":CHAT,"requestId":request_id,"secretId":secret_id,"value":sentinel}),
        )
        .await
        .unwrap();
    let result = tokio::time::timeout(Duration::from_secs(5), operation)
        .await
        .unwrap()
        .unwrap();
    if command {
        let output = serde_json::to_string(&result.unwrap()).unwrap();
        assert!(output.contains("completed successfully"));
        assert!(!output.contains("sentinel"));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("completed")).unwrap(),
            "done"
        );
    } else {
        // Invalid header stops before network access, with a value-free error.
        assert!(!result.unwrap_err().to_string().contains("sentinel"));
    }
    wait_for(
        || {
            entries_now(&core).iter().any(|e| {
                e.parts
                    .iter()
                    .any(|p| matches!(p, MessagePart::Input { resolved: true, .. }))
            })
        },
        "resolved private card",
    )
    .await;
    assert!(
        !serde_json::to_string(&entries(&core))
            .unwrap()
            .contains("private-e2e-sentinel")
    );
    fn assert_no_secret(path: &std::path::Path) {
        for entry in std::fs::read_dir(path).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                assert_no_secret(&path);
            } else if let Ok(bytes) = std::fs::read(&path) {
                assert!(
                    !bytes
                        .windows(b"private-e2e-sentinel".len())
                        .any(|w| w == b"private-e2e-sentinel"),
                    "secret persisted in {}",
                    path.display()
                );
            }
        }
    }
    assert_no_secret(dir.path());
    core.sessions.interrupt(CHAT).await.unwrap();
}

/// Asks two questions, of which only the first takes files, and says back
/// what it was told.
struct RepeatsAnswers;
#[async_trait]
impl Harness for RepeatsAnswers {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Repeats answers"
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::TurnBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        _request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let question = |id: &str, takes_files: bool| zuse_protocol::UserInputQuestion {
            approval_prompt: None,
            approval: None,
            id: id.into(),
            header: "Pick".into(),
            question: "Which one?".into(),
            options: vec!["a".into(), "b".into()],
            prefill: None,
            multiline: false,
            multi_select: false,
            takes_files,
        };
        let asked = vec![question("free", true), question("fixed", false)];
        let answers = (controls.request_input)(asked);
        let told = futures::stream::once(async move {
            let answers = answers.await.unwrap_or_default();
            let said = answers.iter().map(|answer| answer.labels.join("|"));
            Ok(AgentEvent::TextDelta {
                text: said.collect::<Vec<_>>().join(" / "),
            })
        });
        let end = futures::stream::once(async { Ok(done(DoneStatus::Completed)) });
        Ok(told.chain(end).boxed())
    }
}

/// The agent is told where the files are. The chat keeps the answer the way
/// it was given, and a question that takes no files gets none.
#[tokio::test(flavor = "multi_thread")]
async fn files_given_with_an_answer_reach_the_agent_and_stay_in_the_chat() {
    let dir = tempfile::tempdir().unwrap();
    let core = assemble(dir.path(), Arc::new(RepeatsAnswers));
    let handle = core.doc_host.open(CHAT).unwrap();
    queue_as_viewer(
        handle.doc(),
        "cmd-run",
        SessionCommandPayload::Run {
            request: run_request("ask me"),
            message_id: "m-1".into(),
        },
    );
    let open = || {
        let parts = entries_now(&core).into_iter().flat_map(|entry| entry.parts);
        parts.into_iter().find_map(|part| match part {
            MessagePart::Input {
                request_id,
                resolved: false,
                ..
            } => Some(request_id),
            _ => None,
        })
    };
    wait_for(|| open().is_some(), "the question").await;
    let given = |id: &str, label: &str, file: &str| zuse_protocol::UserInputAnswer {
        question_id: id.into(),
        labels: vec![label.into()],
        attachments: vec![file.into()],
    };
    queue_as_viewer(
        handle.doc(),
        "cmd-answer",
        SessionCommandPayload::RespondInput {
            request_id: open().unwrap(),
            answers: vec![
                given("free", "Like this", "/up/sketch.png"),
                given("fixed", "b", "/up/refused.png"),
            ],
        },
    );
    let status = || core.sessions.session_status(CHAT).map(|s| s.status);
    wait_for(
        || open().is_none() && status() == Some(SessionStatus::Idle),
        "the end of the turn",
    )
    .await;
    let parts: Vec<_> = entries(&core).into_iter().flat_map(|e| e.parts).collect();
    let told = parts.iter().find_map(|part| match part {
        MessagePart::Text { text, .. } if text.contains(" / ") => Some(text.clone()),
        _ => None,
    });
    let told = told.expect("the agent says what it was told");
    assert!(told.starts_with("Like this\n"), "{told}");
    assert!(told.ends_with("- /up/sketch.png / b"), "{told}");
    let kept = parts.into_iter().find_map(|part| match part {
        MessagePart::Input { answers, .. } => Some(answers),
        _ => None,
    });
    let kept: Vec<_> = kept
        .into_iter()
        .flatten()
        .map(|answer| (answer.labels, answer.attachments))
        .collect();
    assert_eq!(
        kept,
        [
            (
                vec!["Like this".to_owned()],
                vec!["/up/sketch.png".to_owned()]
            ),
            (vec!["b".to_owned()], vec![]),
        ]
    );
}
