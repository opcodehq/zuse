//! A live runtime is the agent's whole process — its background subagents and
//! background shells included. Sending the next message, steering, "send
//! now", switching models, or leaving a session parked must never tear it
//! down behind the user's back (2026-09-29: "sometimes sending a message
//! closes the existing claude session and re-opens it … it kills subagents
//! and sub processes"). The user's Stop is the one deliberate teardown.
//!
//! The harness here models one persistent agent process per `run()`: every
//! `run()` is a spawn, the `interrupt` token is its death, a turn stop ends
//! only the turn, and the test decides when the "background task" finishes.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;
use tokio::sync::mpsc;

use zuse_doc::{MessageStatus, SessionCommandPayload};
use zuse_engine::{EngineCore, HarnessRegistry};
use zuse_protocol::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SessionStatus, SteeringMode,
};
use zuse_providers::{Harness, HarnessError, RunControls, TurnControl};

const CHAT: &str = "chat-runtime-survival";

#[derive(Default)]
struct Ledger {
    spawns: AtomicUsize,
    kills: AtomicUsize,
    /// Every prompt the live process received, with its image count.
    prompts: Mutex<Vec<(String, usize)>>,
    /// The latest runtime's turn control (the test flips its background work).
    turn: Mutex<Option<TurnControl>>,
    /// The model each in-place reconfiguration switched the process to.
    reconfigured: Mutex<Vec<Option<String>>>,
    /// The model each process was spawned with.
    spawned_models: Mutex<Vec<Option<String>>>,
    spawned_resumes: Mutex<Vec<Option<String>>>,
    /// Ends a turn whose prompt contains `wait`.
    release: tokio::sync::Notify,
}

/// One persistent agent process per `run()`. A prompt containing `hold`
/// stays in flight until stopped; any other prompt completes at once. A
/// steer containing `vanish` kills the process before it confirms the steer.
/// A prompt containing `wait` runs until the test releases it.
struct ProcessHarness {
    ledger: Arc<Ledger>,
    /// Model changes apply to the live process (`set_model`-style).
    adopts_config: bool,
    /// Takes input only between turns (Hermes, Antigravity): the engine
    /// holds sends made mid-turn for the turn's end.
    turn_boundary: bool,
}

fn done(status: DoneStatus) -> AgentEvent {
    AgentEvent::Done {
        status,
        result: None,
        error: None,
        session_id: Some("provider-session".into()),
    }
}

#[async_trait]
impl Harness for ProcessHarness {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Process"
    }
    fn supports_steering(&self) -> bool {
        true
    }
    fn steering_mode(&self) -> SteeringMode {
        if self.turn_boundary {
            SteeringMode::TurnBoundary
        } else {
            SteeringMode::StepBoundary
        }
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[ReasoningLevel::Medium, ReasoningLevel::High]
    }
    fn deterministic_turn_end(&self) -> bool {
        true
    }
    fn stops_turn_in_place(&self) -> bool {
        true
    }
    fn reconfigures_in_place(&self, live: &RunRequest, next: &RunRequest) -> bool {
        self.adopts_config && live.cwd == next.cwd
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        mut controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let ledger = self.ledger.clone();
        ledger.spawns.fetch_add(1, Ordering::SeqCst);
        ledger
            .spawned_resumes
            .lock()
            .unwrap()
            .push(request.resume.clone());
        ledger
            .spawned_models
            .lock()
            .unwrap()
            .push(request.model.clone());
        *ledger.turn.lock().unwrap() = Some(controls.turn.clone());
        let (tx, rx) = mpsc::channel::<Result<AgentEvent, HarnessError>>(64);
        tokio::spawn(async move {
            let turn = controls.turn.clone();
            let send = |event: AgentEvent| {
                let tx = tx.clone();
                async move { tx.send(Ok(event)).await.is_ok() }
            };
            let prompt = |text: &str, images: usize| {
                ledger
                    .prompts
                    .lock()
                    .unwrap()
                    .push((text.to_owned(), images));
                text.contains("hold")
            };
            let _ = send(AgentEvent::SessionStarted {
                harness: HarnessId::Mock,
                model: "process".into(),
                tools: vec![],
                cwd: request.cwd.clone(),
                session_id: "provider-session".into(),
                assistant_message_id: "a0".into(),
            })
            .await;
            let holding = prompt(&request.prompt, request.attachments.len());
            let _ = send(AgentEvent::TextDelta {
                text: format!("on it: {}", request.prompt),
            })
            .await;
            if request.prompt == "background unread" {
                ledger.release.notified().await;
                let _ = send(AgentEvent::SteerBoundary {
                    assistant_message_id: None,
                    next_assistant_message_id: None,
                    message_id: None,
                })
                .await;
                let _ = send(done(DoneStatus::Completed)).await;
                // Exit without receiving the queued steer.
                return;
            }
            let mut waiting = request.prompt.contains("wait");
            if !holding && !waiting && !send(done(DoneStatus::Completed)).await {
                return;
            }
            loop {
                tokio::select! {
                    biased;
                    _ = ledger.release.notified(), if waiting => {
                        waiting = false;
                        if !send(done(DoneStatus::Completed)).await {
                            return;
                        }
                    }
                    _ = controls.interrupt.cancelled() => {
                        // The process dies, and its background work with it.
                        ledger.kills.fetch_add(1, Ordering::SeqCst);
                        let _ = send(done(DoneStatus::Interrupted)).await;
                        return;
                    }
                    _ = turn.stop_requested() => {
                        if !send(done(DoneStatus::Interrupted)).await {
                            return;
                        }
                    }
                    steer = controls.steering.recv() => {
                        let Some(steer) = steer else { return };
                        if steer.prompt.contains("provisional") {
                            let receipt_first = steer.prompt.contains("receipt-first");
                            if receipt_first {
                                let _ = send(AgentEvent::DeliveryAcknowledged {
                                    message_id: steer.message_id.clone().unwrap(),
                                }).await;
                            }
                            let _ = send(AgentEvent::SteerBoundary {
                                assistant_message_id: None,
                                next_assistant_message_id: Some("provisional-assistant".into()),
                                message_id: steer.message_id.clone(),
                            }).await;
                            let _ = send(AgentEvent::TextDelta { text: "provisional output".into() }).await;
                            ledger.release.notify_one();
                            if steer.prompt.contains("receipt") {
                                if !receipt_first {
                                    let _ = send(AgentEvent::DeliveryAcknowledged {
                                        message_id: steer.message_id.clone().unwrap(),
                                    }).await;
                                }
                                let _ = send(done(DoneStatus::Completed)).await;
                            }
                            if steer.prompt.contains("refused-done") {
                                let _ = send(done(DoneStatus::Completed)).await;
                            }
                            if steer.prompt.contains("stop") {
                                controls.interrupt.cancelled().await;
                                let _ = send(done(DoneStatus::Interrupted)).await;
                            }
                            // A refused injection never established delivery.
                            return;
                        }
                        if steer.prompt.contains("vanish") {
                            return;
                        }
                        if let Some(config) = &steer.config {
                            ledger.reconfigured.lock().unwrap().push(config.model.clone());
                        }
                        let holding = prompt(&steer.prompt, steer.attachments.len());
                        let boundary = AgentEvent::Steered {
                            assistant_message_id: None,
                            next_assistant_message_id: None,
                            message_id: None,
                        };
                        if !send(boundary).await
                            || !send(AgentEvent::TextDelta { text: format!("on it: {}", steer.prompt) }).await
                        {
                            return;
                        }
                        waiting = steer.prompt.contains("wait");
                        if !holding && !waiting && !send(done(DoneStatus::Completed)).await {
                            return;
                        }
                    }
                }
            }
        });
        Ok(
            futures::stream::unfold(rx, |mut rx| async move { rx.recv().await.map(|e| (e, rx)) })
                .boxed(),
        )
    }
}

struct Rig {
    core: EngineCore,
    ledger: Arc<Ledger>,
    _dir: tempfile::TempDir,
}

fn rig() -> Rig {
    rig_with(false)
}

fn rig_with(adopts_config: bool) -> Rig {
    rig_full(adopts_config, false)
}

fn rig_full(adopts_config: bool, turn_boundary: bool) -> Rig {
    let ledger = Arc::new(Ledger::default());
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(ProcessHarness {
        ledger: ledger.clone(),
        adopts_config,
        turn_boundary,
    }));
    let dir = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble(dir.path(), Arc::new(registry), HarnessId::Mock, None)
        .expect("engine core assembles");
    Rig {
        core,
        ledger,
        _dir: dir,
    }
}

fn request(prompt: &str) -> RunRequest {
    RunRequest {
        plan: false,
        mcp: None,
        prompt: prompt.into(),
        harness: Some(HarnessId::Mock),
        model: Some("process-1".into()),
        reasoning: Some(ReasoningLevel::High),
        model_options: serde_json::Map::from_iter([("fastMode".into(), serde_json::json!(true))]),
        cwd: "/tmp".into(),
        sandbox: SandboxLevel::WorkspaceWrite,
        auto_approve: false,
        attachments: Vec::new(),
        worktree: None,
        resume: None,
    }
}

fn status(core: &EngineCore) -> Option<SessionStatus> {
    core.sessions.session_status(CHAT).map(|s| s.status)
}

async fn wait_for(mut predicate: impl FnMut() -> bool, what: &str) {
    // Generous: CI runs many test processes per core. A real hang still fails
    // here, well before nextest's 60 s kill.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while !predicate() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn settle(rig: &Rig, prompts: usize) {
    wait_for(
        || {
            status(&rig.core) == Some(SessionStatus::Idle)
                && rig.ledger.prompts.lock().unwrap().len() >= prompts
        },
        "the turn to park",
    )
    .await;
}

/// A message the runtime accepted but died before confirming is replayed as
/// it was sent — its images and configuration included, under its own id —
/// not as the chat's latest request with the images stripped.
#[tokio::test]
async fn a_message_orphaned_by_a_dying_runtime_replays_as_sent() {
    let rig = rig_with(true);
    rig.core
        .sessions
        .dispatch(CHAT, HarnessId::Mock, request("hold: working"), None)
        .await
        .unwrap();
    wait_for(
        || rig.ledger.prompts.lock().unwrap().len() == 1,
        "the agent to be running the turn",
    )
    .await;

    let mut sent = request("vanish: what is in this screenshot?");
    sent.model = Some("process-2".into());
    sent.attachments = vec!["/tmp/shot.png".into()];
    rig.core
        .sessions
        .dispatch(CHAT, HarnessId::Mock, sent, Some("m-orphan".into()))
        .await
        .unwrap();
    settle(&rig, 2).await;

    assert_eq!(
        rig.ledger.spawns.load(Ordering::SeqCst),
        2,
        "a fresh runtime"
    );
    assert_eq!(
        rig.ledger.prompts.lock().unwrap()[1],
        ("vanish: what is in this screenshot?".to_string(), 1),
        "the image survived the replay"
    );
    assert_eq!(
        rig.ledger.spawned_models.lock().unwrap()[1].as_deref(),
        Some("process-2"),
        "the configuration it was sent with"
    );
    let entries = rig
        .core
        .doc_host
        .open(CHAT)
        .unwrap()
        .doc()
        .read_entries()
        .unwrap();
    let orphan: Vec<_> = entries
        .iter()
        .filter(|e| e.role == zuse_doc::MessageRole::User && e.id != entries[0].id)
        .map(|e| e.id.as_str())
        .collect();
    assert_eq!(orphan, ["m-orphan"], "one entry, under its own id");
    rig.core.chat_runtime.stop_runs().await;
}

/// "Send now" replaces the in-flight turn but keeps the runtime and its
/// background work; the user's Stop is a hard boundary that tears all of it
/// down, and the next message starts a fresh process.
#[tokio::test]
async fn send_now_keeps_the_runtime_and_stop_tears_it_down() {
    let rig = rig();
    rig.core
        .sessions
        .dispatch(CHAT, HarnessId::Mock, request("hold: build it"), None)
        .await
        .unwrap();
    wait_for(
        || rig.ledger.turn.lock().unwrap().is_some(),
        "the runtime to start",
    )
    .await;
    let turn = rig.ledger.turn.lock().unwrap().clone().unwrap();
    turn.set_background(1);
    wait_for(
        || status(&rig.core) == Some(SessionStatus::Working),
        "the turn to run",
    )
    .await;

    // Send now: the turn ends in place.
    assert!(rig.core.sessions.stop_turn(CHAT).await.unwrap());
    assert_eq!(status(&rig.core), Some(SessionStatus::Idle));
    let doc = rig.core.doc_host.open(CHAT).unwrap();
    assert!(
        doc.doc()
            .read_entries()
            .unwrap()
            .iter()
            .any(|entry| entry.status == Some(MessageStatus::Aborted)),
        "the replaced turn reads as stopped"
    );
    assert_eq!(rig.ledger.kills.load(Ordering::SeqCst), 0, "no teardown");
    assert!(
        !rig.core.sessions.stop_turn(CHAT).await.unwrap(),
        "a parked runtime has no turn to stop"
    );
    rig.core
        .sessions
        .dispatch(CHAT, HarnessId::Mock, request("hold: again"), None)
        .await
        .unwrap();
    wait_for(
        || {
            status(&rig.core) == Some(SessionStatus::Working)
                && rig.ledger.prompts.lock().unwrap().len() == 2
        },
        "the second turn to run",
    )
    .await;
    assert_eq!(rig.ledger.spawns.load(Ordering::SeqCst), 1, "one process");
    assert!(turn.background_live());

    // Stop (the Cancel command): the runtime and its work are gone.
    rig.core
        .doc_host
        .queue_command(CHAT, SessionCommandPayload::Interrupt {})
        .unwrap();
    wait_for(
        || status(&rig.core) == Some(SessionStatus::Idle),
        "stop to settle",
    )
    .await;
    wait_for(
        || rig.ledger.kills.load(Ordering::SeqCst) == 1,
        "the runtime to be torn down",
    )
    .await;
    assert!(!rig.core.sessions.live_run_steerable(CHAT));

    // The next message starts a fresh process.
    rig.core
        .sessions
        .dispatch(CHAT, HarnessId::Mock, request("status?"), None)
        .await
        .unwrap();
    settle(&rig, 3).await;
    assert_eq!(rig.ledger.spawns.load(Ordering::SeqCst), 2);
    rig.core.chat_runtime.stop_runs().await;
}

/// Send pressed right after Stop: it used to land in the mailbox of the
/// runtime the Stop was tearing down, and an interrupted run re-dispatches
/// nothing — the message showed as sent and never ran.
#[tokio::test]
async fn a_send_right_after_stop_runs_in_a_fresh_runtime() {
    let rig = rig();
    rig.core
        .sessions
        .dispatch(CHAT, HarnessId::Mock, request("hold: working"), None)
        .await
        .unwrap();
    wait_for(
        || rig.ledger.prompts.lock().unwrap().len() == 1,
        "the agent to be running the turn",
    )
    .await;
    rig.core
        .doc_host
        .queue_command(CHAT, SessionCommandPayload::Interrupt {})
        .unwrap();
    rig.core
        .doc_host
        .queue_command(
            CHAT,
            SessionCommandPayload::Run {
                request: request("after the stop"),
                message_id: "m-2".into(),
            },
        )
        .unwrap();
    wait_for(
        || {
            rig.ledger
                .prompts
                .lock()
                .unwrap()
                .iter()
                .any(|(p, _)| p == "after the stop")
        },
        "the message sent after Stop to run",
    )
    .await;
    settle(&rig, 2).await;
    assert_eq!(rig.ledger.kills.load(Ordering::SeqCst), 1);
    assert_eq!(
        rig.ledger.spawns.load(Ordering::SeqCst),
        2,
        "a fresh runtime"
    );
    rig.core.chat_runtime.stop_runs().await;
}

/// The raw race under the command plane: a routed send accepted into a
/// runtime after its Stop began is re-dispatched, never dropped.
#[tokio::test]
async fn a_send_accepted_by_a_stopping_runtime_is_redispatched() {
    let rig = rig();
    rig.core
        .sessions
        .dispatch(CHAT, HarnessId::Mock, request("hold: working"), None)
        .await
        .unwrap();
    wait_for(
        || rig.ledger.prompts.lock().unwrap().len() == 1,
        "the agent to be running the turn",
    )
    .await;
    let (stop, send) = tokio::join!(
        rig.core.sessions.interrupt(CHAT),
        rig.core
            .sessions
            .dispatch(CHAT, HarnessId::Mock, request("racing the stop"), None)
    );
    stop.unwrap();
    send.unwrap();
    wait_for(
        || {
            rig.ledger
                .prompts
                .lock()
                .unwrap()
                .iter()
                .filter(|(p, _)| p == "racing the stop")
                .count()
                >= 1
                && status(&rig.core) == Some(SessionStatus::Idle)
        },
        "the racing message to run",
    )
    .await;
    assert_eq!(
        rig.ledger.kills.load(Ordering::SeqCst),
        1,
        "the Stop tore it down"
    );
    rig.core.chat_runtime.stop_runs().await;
}

#[tokio::test]
async fn provisional_split_survives_refusal_and_runtime_failure() {
    let rig = rig_with(true);
    rig.core
        .sessions
        .dispatch(CHAT, HarnessId::Mock, request("hold: first"), None)
        .await
        .unwrap();
    wait_for(
        || rig.ledger.prompts.lock().unwrap().len() == 1,
        "first turn",
    )
    .await;
    rig.core
        .sessions
        .dispatch(
            CHAT,
            HarnessId::Mock,
            request("provisional refused"),
            Some("pending-id".into()),
        )
        .await
        .unwrap();
    settle(&rig, 2).await;
    assert_eq!(rig.ledger.spawns.load(Ordering::SeqCst), 2);
    assert_eq!(
        rig.ledger.prompts.lock().unwrap()[1].0,
        "provisional refused"
    );
    rig.core.shutdown().await;
}

#[tokio::test]
async fn explicit_stop_cancels_a_provisionally_split_steer() {
    let rig = rig_with(true);
    rig.core
        .sessions
        .dispatch(CHAT, HarnessId::Mock, request("hold: first"), None)
        .await
        .unwrap();
    wait_for(
        || rig.ledger.prompts.lock().unwrap().len() == 1,
        "first turn",
    )
    .await;
    rig.core
        .sessions
        .dispatch(
            CHAT,
            HarnessId::Mock,
            request("provisional stop"),
            Some("pending-stop-id".into()),
        )
        .await
        .unwrap();
    rig.ledger.release.notified().await;
    wait_for(|| rig.core.doc_host.open(CHAT).unwrap().doc().read_entries().unwrap().iter().any(|entry|
        entry.parts.iter().any(|part| matches!(part, zuse_doc::MessagePart::Text { text, .. } if text == "provisional output"))), "provisional split").await;
    rig.core.sessions.interrupt(CHAT).await.unwrap();
    wait_for(
        || {
            !rig.core
                .sessions
                .session_status(CHAT)
                .is_some_and(|s| s.status == SessionStatus::Working)
        },
        "runtime stopped",
    )
    .await;
    assert_eq!(rig.ledger.spawns.load(Ordering::SeqCst), 1);
    assert_eq!(rig.ledger.prompts.lock().unwrap().len(), 1);
    rig.core.shutdown().await;
}

#[tokio::test]
async fn exact_receipt_after_provisional_split_prevents_replay() {
    receipt_and_boundary_preserve_execution("provisional receipt").await;
}

async fn receipt_and_boundary_preserve_execution(prompt: &str) {
    let rig = rig_with(true);
    let facts = Arc::new(Mutex::new(Vec::new()));
    let observed = facts.clone();
    rig.core
        .chat_runtime
        .set_execution_observer(Arc::new(move |fact| {
            observed.lock().unwrap().push(fact.clone());
            Ok(())
        }))
        .unwrap();
    rig.core
        .sessions
        .dispatch(
            CHAT,
            HarnessId::Mock,
            request("hold: first"),
            Some("first-id".into()),
        )
        .await
        .unwrap();
    wait_for(
        || rig.ledger.prompts.lock().unwrap().len() == 1,
        "first turn",
    )
    .await;
    rig.core
        .sessions
        .dispatch(
            CHAT,
            HarnessId::Mock,
            request(prompt),
            Some("receipt-id".into()),
        )
        .await
        .unwrap();
    rig.ledger.release.notified().await;
    wait_for(|| !rig.core.sessions.has_run(CHAT), "runtime exit").await;
    assert_eq!(rig.ledger.spawns.load(Ordering::SeqCst), 1);
    let facts = facts.lock().unwrap();
    assert!(
        facts.iter().any(|fact| fact.message_id == "receipt-id"
            && fact.assistant_message_id.as_deref() == Some("provisional-assistant")
            && fact.state == zuse_engine::execution_progress::State::Running),
        "{facts:?}"
    );
    drop(facts);
    rig.core.shutdown().await;
}
