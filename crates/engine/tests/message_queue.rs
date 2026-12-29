//! The pending-message queue: what happens to a message typed while the agent
//! is busy, and how it eventually reaches the agent.
//!
//! The policy under test (`DocHost::drain_queue`):
//! - idle agent → the queue drains immediately, in order;
//! - busy agent that only takes input at a turn boundary → the queue HOLDS,
//!   and flushes when the turn ends;
//! - busy agent, including one that takes input mid-turn → held until turn end;
//! - "send now" → joins the turn or goes next; it never stops one.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;

use zuse_doc::{MessagePart, MessageRole, SessionCommandPayload, SessionMessageEntry};
use zuse_engine::{EngineCore, HarnessRegistry};
use zuse_protocol::chat_queue::{BeginEditOutcome, Finish, FinishEditOutcome, QueuedText};
use zuse_protocol::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SteeringMode,
    UserInputQuestion,
};
use zuse_providers::{Harness, HarnessError, RunControls};

const CHAT: &str = "chat-queue";

/// A turn that does not end until the test says so, so "the agent is busy" is
/// a state the test controls rather than races.
struct HeldHarness {
    id: HarnessId,
    steering: SteeringMode,
    finish: tokio::sync::broadcast::Sender<DoneStatus>,
    prompts: Arc<Mutex<Vec<String>>>,
    requests: Mutex<Vec<RunRequest>>,
    mailbox_gate: Mutex<Option<Arc<tokio::sync::Notify>>>,
    /// Park the first turn on a question instead of just hanging, so the chat
    /// sits in `AwaitingInput` rather than `Working`.
    asks: bool,
    /// The turn takes no messages at all.
    deaf: std::sync::atomic::AtomicBool,
}

impl HeldHarness {
    fn new(steering: SteeringMode) -> (Arc<Self>, Arc<Mutex<Vec<String>>>) {
        Self::build(steering, false)
    }

    fn build(steering: SteeringMode, asks: bool) -> (Arc<Self>, Arc<Mutex<Vec<String>>>) {
        Self::build_as(HarnessId::Mock, steering, asks)
    }

    fn build_as(
        id: HarnessId,
        steering: SteeringMode,
        asks: bool,
    ) -> (Arc<Self>, Arc<Mutex<Vec<String>>>) {
        let (finish, _) = tokio::sync::broadcast::channel(16);
        let prompts = Arc::new(Mutex::new(Vec::new()));
        (
            Arc::new(Self {
                id,
                steering,
                finish,
                prompts: prompts.clone(),
                requests: Mutex::new(Vec::new()),
                mailbox_gate: Mutex::new(None),
                asks,
                deaf: Default::default(),
            }),
            prompts,
        )
    }
}

#[async_trait]
impl Harness for HeldHarness {
    fn id(&self) -> HarnessId {
        self.id
    }
    fn display_name(&self) -> &str {
        "Held"
    }
    fn supports_steering(&self) -> bool {
        !self.deaf.load(std::sync::atomic::Ordering::Relaxed)
    }
    fn steering_mode(&self) -> SteeringMode {
        self.steering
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
        // Publishing a received prompt is the fixture's runtime-admission barrier.
        // Subscribe first so a test may safely finish that turn after observing it.
        let finish = self.finish.subscribe();
        self.prompts.lock().unwrap().push(request.prompt.clone());
        self.requests.lock().unwrap().push(request.clone());
        let answer = self.asks.then(|| {
            // Only the engine can mint a request id it will honour, so the
            // question has to go through controls rather than the stream.
            (controls.request_input)(vec![UserInputQuestion {
                approval_prompt: None,
                approval: None,
                id: "q1".into(),
                header: "Choose".into(),
                question: "which one?".into(),
                options: vec!["a".into(), "b".into()],
                prefill: None,
                multiline: false,
                multi_select: false,
                takes_files: false,
            }])
        });
        let steering = controls.steering;
        let prompts = self.prompts.clone();
        let gate = self.mailbox_gate.lock().unwrap().take();
        let started = futures::stream::iter(vec![Ok(AgentEvent::SessionStarted {
            harness: HarnessId::Mock,
            model: "mock-1".into(),
            tools: vec![],
            cwd: request.cwd.clone(),
            session_id: "sess-queue".into(),
            assistant_message_id: format!("a-{}", request.prompt),
        })]);
        let done = futures::stream::unfold(
            (finish, steering, prompts, false),
            |(mut finish, mut steering, prompts, ended)| async move {
                if ended {
                    return None;
                }
                let (event, ended) = tokio::select! {
                    status = finish.recv() => (AgentEvent::Done { status: status.unwrap_or(DoneStatus::Completed), result: None, error: None, session_id: Some("sess-queue".into()) }, true),
                    steer = steering.recv() => match steer {
                        Some(message) => {
                            prompts.lock().unwrap().push(message.prompt);
                            (AgentEvent::Steered { assistant_message_id: None, next_assistant_message_id: Some(uuid::Uuid::new_v4().to_string()), message_id: None }, false)
                        }
                        None => (AgentEvent::Done { status: DoneStatus::Completed, result: None, error: None, session_id: Some("sess-queue".into()) }, true),
                    }
                };
                Some((Ok(event), (finish, steering, prompts, ended)))
            },
        );
        let gated = futures::stream::once(async move {
            if let Some(gate) = gate {
                gate.notified().await;
            }
            done
        })
        .flatten();
        // A live question owns its receiver until the run finishes. Dropping it
        // now explicitly cancels the engine-owned input lifecycle.
        Ok(started
            .chain(gated)
            .inspect(move |_| {
                let _ = &answer;
            })
            .boxed())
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
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
}

fn queue_texts(core: &EngineCore) -> Vec<String> {
    core.doc_host
        .open(CHAT)
        .ok()
        .and_then(|h| h.doc().read_queue().ok())
        .unwrap_or_default()
        .into_iter()
        .map(|item| item.text)
        .collect()
}

fn user_messages(core: &EngineCore) -> Vec<String> {
    let entries: Vec<SessionMessageEntry> = core
        .doc_host
        .open(CHAT)
        .ok()
        .and_then(|h| h.doc().read_entries().ok())
        .unwrap_or_default();
    entries
        .iter()
        .filter(|e| e.role == MessageRole::User)
        .map(|e| {
            e.parts
                .iter()
                .filter_map(|p| match p {
                    MessagePart::Text { text, .. } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("")
        })
        .collect()
}

fn user_message_id(core: &EngineCore, text: &str) -> Option<String> {
    core.doc_host
        .open(CHAT)
        .ok()?
        .doc()
        .read_entries()
        .ok()?
        .into_iter()
        .find(|entry| {
            entry.role == MessageRole::User
                && entry.parts.iter().any(
                    |part| matches!(part, MessagePart::Text { text: body, .. } if body == text),
                )
        })
        .map(|entry| entry.id)
}

async fn setup(steering: SteeringMode) -> (EngineCore, Arc<HeldHarness>, Arc<Mutex<Vec<String>>>) {
    setup_with(HeldHarness::new(steering)).await
}

async fn setup_with(
    built: (Arc<HeldHarness>, Arc<Mutex<Vec<String>>>),
) -> (EngineCore, Arc<HeldHarness>, Arc<Mutex<Vec<String>>>) {
    let tmp = tempfile::tempdir().unwrap();
    // Leak the tempdir guard: the engine outlives this helper and the test only
    // cares that the path is unique per run.
    let path = tmp.keep();
    let (harness, prompts) = built;
    let core = assemble_at(&path.join("data"), harness.clone());
    create_chat(&core).await;
    (core, harness, prompts)
}

fn assemble_at(path: &std::path::Path, harness: Arc<HeldHarness>) -> EngineCore {
    let registry = HarnessRegistry::new();
    registry.register(harness);
    EngineCore::assemble(path, Arc::new(registry), HarnessId::Mock, None)
        .expect("engine core assembles")
}

async fn create_chat(core: &EngineCore) {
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
    // Pre-title so the auto-titler never dispatches a harness request of its own.
    core.workspace
        .rename_chat(CHAT, "Pre-titled")
        .expect("rename chat");
}

/// Nothing is running, so a queued message is just a message: it goes out at
/// once, and the queue is empty again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queue_drains_immediately_when_the_agent_is_idle() {
    let (core, harness, prompts) = setup(SteeringMode::TurnBoundary).await;

    let queued_id = core
        .doc_host
        .queue_message(CHAT, "first", Vec::new())
        .expect("queue message");

    wait_for(
        || prompts.lock().unwrap().iter().any(|p| p == "first"),
        "the queued message to dispatch",
    )
    .await;
    wait_for(
        || user_message_id(&core, "first").as_deref() == Some(queued_id.as_str()),
        "the queue id to become the transcript message id",
    )
    .await;
    wait_for(|| queue_texts(&core).is_empty(), "the queue to empty").await;

    let _ = harness.finish.send(DoneStatus::Completed);
    core.shutdown().await;
}

/// A turn-boundary agent cannot take a message mid-turn, so the queue holds it —
/// visible, editable — and sends it when the turn ends. This is the case the
/// composer's steering warning is about.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queue_holds_during_a_turn_and_flushes_in_order_at_its_end() {
    let (core, harness, prompts) = setup(SteeringMode::TurnBoundary).await;

    // Start a turn and let it hang.
    core.doc_host
        .queue_message(CHAT, "opening", Vec::new())
        .expect("queue opening");
    wait_for(
        || prompts.lock().unwrap().iter().any(|p| p == "opening"),
        "the first turn to start",
    )
    .await;

    let second_id = core
        .doc_host
        .queue_message(CHAT, "second", Vec::new())
        .expect("queue second");
    let third_id = core
        .doc_host
        .queue_message(CHAT, "third", Vec::new())
        .expect("queue third");

    // Both must still be sitting there: the agent is busy and cannot be steered.
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(queue_texts(&core), vec!["second", "third"]);
    assert!(!prompts.lock().unwrap().iter().any(|p| p == "second"));

    // Turn ends → the queue flushes, head first.
    let _ = harness.finish.send(DoneStatus::Completed);
    wait_for(
        || prompts.lock().unwrap().iter().any(|p| p == "second"),
        "the queue to flush at turn end",
    )
    .await;
    wait_for(
        || user_message_id(&core, "second").as_deref() == Some(second_id.as_str()),
        "the held queue id to become the next-turn message id",
    )
    .await;
    assert_eq!(
        queue_texts(&core),
        vec!["third"],
        "only the head goes: the next turn is now running"
    );

    let _ = harness.finish.send(DoneStatus::Completed);
    wait_for(
        || prompts.lock().unwrap().iter().any(|p| p == "third"),
        "the rest of the queue to flush",
    )
    .await;
    wait_for(
        || user_message_id(&core, "third").as_deref() == Some(third_id.as_str()),
        "the next held queue id to remain stable too",
    )
    .await;
    let order = prompts.lock().unwrap().clone();
    let sent: Vec<&String> = order
        .iter()
        .filter(|p| ["opening", "second", "third"].contains(&p.as_str()))
        .collect();
    assert_eq!(
        sent,
        vec!["opening", "second", "third"],
        "queued messages keep their order"
    );

    let _ = harness.finish.send(DoneStatus::Completed);
    core.shutdown().await;
}

/// Failed model turns are not successful queue boundaries. Keep every later
/// message durable and visible until the user explicitly decides to continue.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_turn_pauses_queue_until_an_explicit_send_then_preserves_order() {
    let (core, harness, prompts) = setup(SteeringMode::TurnBoundary).await;
    let handle = core.doc_host.open(CHAT).unwrap();
    let mut pauses = handle.watch_queue_pause();
    core.doc_host
        .queue_message(CHAT, "opening", vec![])
        .unwrap();
    wait_for(|| prompts.lock().unwrap().len() == 1, "opening turn").await;
    let second = core.doc_host.queue_message(CHAT, "second", vec![]).unwrap();
    core.doc_host.queue_message(CHAT, "third", vec![]).unwrap();
    // Discard notifications from setup; the failure itself must publish pause.
    pauses.borrow_and_update();
    harness.finish.send(DoneStatus::Errored).unwrap();
    wait_for(|| handle.queue_paused(), "failed turn to pause the queue").await;
    assert!(
        pauses.has_changed().unwrap(),
        "pause is published to watchers"
    );
    assert!(
        handle.doc().queue_paused().unwrap(),
        "pause is durable in the document"
    );
    assert_eq!(queue_texts(&core), vec!["second", "third"]);
    assert_eq!(*prompts.lock().unwrap(), vec!["opening"]);
    assert!(
        !user_messages(&core)
            .iter()
            .any(|message| message == "second")
    );

    // Incidental wakeups must never release the failed turn's successors.
    tokio::join!(
        core.doc_host.drain_queue(&handle),
        core.doc_host.drain_queue(&handle)
    );
    assert_eq!(queue_texts(&core), vec!["second", "third"]);
    assert_eq!(*prompts.lock().unwrap(), vec!["opening"]);
    assert_eq!(
        core.sessions.session_status(CHAT).unwrap().status,
        zuse_protocol::SessionStatus::Errored
    );

    // The explicit override must work while status still reads Errored.
    assert!(core.doc_host.send_queued_now(CHAT, &second).await.unwrap());
    wait_for(
        || prompts.lock().unwrap().len() == 2,
        "explicit recovery turn",
    )
    .await;
    assert!(!handle.queue_paused());
    assert!(!handle.doc().queue_paused().unwrap());
    assert_eq!(queue_texts(&core), vec!["third"]);
    assert_eq!(*prompts.lock().unwrap(), vec!["opening", "second"]);
    harness.finish.send(DoneStatus::Completed).unwrap();
    wait_for(
        || prompts.lock().unwrap().len() == 3,
        "FIFO delivery after recovery",
    )
    .await;
    assert_eq!(*prompts.lock().unwrap(), vec!["opening", "second", "third"]);
    harness.finish.send(DoneStatus::Completed).unwrap();
    core.shutdown().await;
}

/// A full mailbox must apply backpressure, never kill the healthy runtime.
#[tokio::test]
async fn saturated_steering_mailbox_waits_without_restarting_or_losing_messages() {
    let (core, harness, prompts) = setup(SteeringMode::StepBoundary).await;
    let gate = Arc::new(tokio::sync::Notify::new());
    *harness.mailbox_gate.lock().unwrap() = Some(gate.clone());
    core.doc_host
        .queue_message(CHAT, "opening", vec![])
        .unwrap();
    wait_for(|| prompts.lock().unwrap().len() == 1, "opening turn").await;
    let sessions = core.sessions.clone();
    let sending = tokio::spawn(async move {
        for i in 0..40 {
            assert!(matches!(
                sessions
                    .steer(CHAT, &format!("burst {i}"), Some(format!("burst-{i}")))
                    .await
                    .unwrap(),
                zuse_engine::SteerOutcome::Accepted
            ));
        }
    });
    wait_for(|| user_messages(&core).len() == 33, "mailbox to fill").await;
    assert!(!sending.is_finished(), "saturation must wait for capacity");
    assert_eq!(harness.requests.lock().unwrap().len(), 1);
    gate.notify_one();
    tokio::time::timeout(Duration::from_secs(5), sending)
        .await
        .unwrap()
        .unwrap();
    wait_for(
        || prompts.lock().unwrap().len() == 41,
        "all accepted messages",
    )
    .await;
    let mut expected = vec!["opening".to_owned()];
    expected.extend((0..40).map(|i| format!("burst {i}")));
    assert_eq!(*prompts.lock().unwrap(), expected);
    assert_eq!(user_messages(&core), expected);
    assert_eq!(harness.requests.lock().unwrap().len(), 1);
    harness.finish.send(DoneStatus::Completed).unwrap();
    core.shutdown().await;
}

/// "Send now" on a queued row never stops the turn that runs, with a file or
/// without: a turn that takes messages gets it, one that reads them only at
/// its end has it as the next message. With nothing running it simply runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn send_now_on_a_queued_message_never_stops_the_turn() {
    for (steering, files) in [
        (SteeringMode::StepBoundary, vec![]),
        (
            SteeringMode::StepBoundary,
            vec!["/repo/shot.png".to_owned()],
        ),
        (SteeringMode::TurnBoundary, vec![]),
        (
            SteeringMode::TurnBoundary,
            vec!["/repo/shot.png".to_owned()],
        ),
    ] {
        let (core, harness, prompts) = setup(steering).await;
        let (_, mut events) = core.sessions.subscribe(CHAT, 0).unwrap();
        let queue = |text: &str, files| core.doc_host.queue_message(CHAT, text, files).unwrap();
        let count = || prompts.lock().unwrap().len();
        queue("opening", vec![]);
        wait_for(|| count() == 1, "the first turn to start").await;
        wait_for(|| core.chat_runtime.turn_in_flight(CHAT), "a running turn").await;

        queue("later", vec![]);
        let urgent = queue("urgent", files.clone());
        assert!(core.doc_host.send_queued_now(CHAT, &urgent).await.unwrap());
        if steering == SteeringMode::StepBoundary {
            wait_for(|| count() == 2, "the running turn to take it").await;
            assert_eq!(queue_texts(&core), ["later"]);
            // A row someone else already took is not an error, just `false`.
            assert!(!core.doc_host.send_queued_now(CHAT, &urgent).await.unwrap());
        } else {
            assert_eq!(queue_texts(&core), ["urgent", "later"]);
            assert_eq!(count(), 1);
        }
        assert!(core.chat_runtime.turn_in_flight(CHAT), "the turn runs on");
        assert_eq!(ended(&mut events), [], "the send stopped nothing");
        assert_eq!(harness.requests.lock().unwrap().len(), 1);

        let _ = harness.finish.send(DoneStatus::Completed);
        wait_for(|| count() >= 2, "the urgent message").await;
        let sent = prompts.lock().unwrap()[1].clone();
        assert!(sent.starts_with("urgent"), "{sent}");
        assert!(files.iter().all(|file| sent.contains(file)), "{sent}");
        core.shutdown().await;
    }
}

/// A positive removal acknowledgement is stronger than a local CRDT delete:
/// the host has serialized it against automatic drain, so ending the current
/// turn cannot materialize the cancelled row in the transcript afterwards.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn acknowledged_removal_cannot_materialize_after_turn_end() {
    let (core, harness, prompts) = setup(SteeringMode::TurnBoundary).await;

    core.doc_host
        .queue_message(CHAT, "opening", Vec::new())
        .expect("queue opening");
    wait_for(
        || prompts.lock().unwrap().iter().any(|p| p == "opening"),
        "the first turn to start",
    )
    .await;

    let id = core
        .doc_host
        .queue_message(CHAT, "cancelled", Vec::new())
        .expect("queue cancelled row");
    assert!(
        core.doc_host
            .remove_queued_message(CHAT, &id)
            .await
            .expect("host removal acknowledgement")
    );

    let _ = harness.finish.send(DoneStatus::Completed);
    let handle = core.doc_host.open(CHAT).expect("open chat doc");
    core.doc_host.drain_queue(&handle).await;

    assert!(queue_texts(&core).is_empty());
    assert!(
        !prompts.lock().unwrap().iter().any(|p| p == "cancelled"),
        "an acknowledged removal must never reach the harness"
    );
    assert!(
        !user_messages(&core).iter().any(|p| p == "cancelled"),
        "an acknowledged removal must never reach the transcript"
    );

    core.shutdown().await;
}

/// Even a malformed or version-skewed UI must not make a non-host engine take
/// a shared queue row and start the chat on the wrong machine.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn explicit_queue_delivery_is_rejected_off_host_without_taking_the_row() {
    let (core, harness, _prompts) = setup(SteeringMode::StepBoundary).await;
    core.workspace
        .set_chat_host(CHAT, "device-remote")
        .expect("move chat host");
    let id = core
        .doc_host
        .queue_message_with_behavior(CHAT, "remote-only", Vec::new(), true)
        .expect("queue held row");

    let send_error = core
        .doc_host
        .send_queued_now(CHAT, &id)
        .await
        .expect_err("non-host send-now must fail");
    assert!(send_error.to_string().contains("does not host chat"));
    assert_eq!(queue_texts(&core), vec!["remote-only"]);

    let remove_error = core
        .doc_host
        .remove_queued_message(CHAT, &id)
        .await
        .expect_err("non-host removal must fail");
    assert!(remove_error.to_string().contains("does not host chat"));
    assert_eq!(queue_texts(&core), vec!["remote-only"]);

    let _ = harness.finish.send(DoneStatus::Completed);
    core.shutdown().await;
}

/// The regression the review caught: `drain_queue` runs from both the
/// doc-change task and the turn-end status watcher, and there is nothing about
/// those two callers that keeps them apart. Driven concurrently against an idle
/// agent, an unserialized drain has both take a different head across the
/// `dispatch` await and both send — the queue empties in one go, which is the
/// "looks sent" failure the whole feature exists to prevent.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_drains_release_one_message() {
    let (core, harness, prompts) = setup(SteeringMode::TurnBoundary).await;
    let handle = core.doc_host.open(CHAT).expect("open chat");

    for text in ["first", "second", "third"] {
        core.doc_host
            .queue_message(CHAT, text, Vec::new())
            .expect("queue");
    }

    tokio::join!(
        core.doc_host.drain_queue(&handle),
        core.doc_host.drain_queue(&handle),
        core.doc_host.drain_queue(&handle),
    );

    wait_for(
        || !prompts.lock().unwrap().is_empty(),
        "the released message to reach the agent",
    )
    .await;
    // Long enough for a second escapee to show up if the drains interleaved.
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(
        queue_texts(&core),
        vec!["second", "third"],
        "one drain released the head; the others found a busy agent"
    );
    assert_eq!(
        prompts.lock().unwrap().clone(),
        vec!["first".to_string()],
        "the agent was handed exactly one prompt"
    );

    let _ = harness.finish.send(DoneStatus::Completed);
    core.shutdown().await;
}

/// Core regression: once BeginEdit wins the same lock as the drain, ending the
/// current turn cannot promote the row until the lease is explicitly resolved.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_acquired_edit_blocks_turn_end_and_commit_sends_the_new_text() {
    let (core, harness, prompts) = setup(SteeringMode::TurnBoundary).await;
    core.doc_host
        .queue_message(CHAT, "opening", Vec::new())
        .expect("queue opening");
    wait_for(
        || prompts.lock().unwrap().iter().any(|p| p == "opening"),
        "opening turn",
    )
    .await;
    let id = core
        .doc_host
        .queue_message(CHAT, "old text", Vec::new())
        .expect("queue editable row");

    let BeginEditOutcome::Acquired {
        lease_id,
        base_text_hash,
        ..
    } = core
        .doc_host
        .begin_queued_message_edit(CHAT, &id, "phone", "view-1")
        .await
        .expect("begin edit")
    else {
        panic!("edit must be acquired");
    };
    let _ = harness.finish.send(DoneStatus::Completed);
    wait_for(
        || !core.chat_runtime.turn_in_flight(CHAT),
        "opening turn to end",
    )
    .await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(queue_texts(&core), vec!["old text"]);
    assert!(!prompts.lock().unwrap().iter().any(|p| p == "old text"));
    assert!(core.doc_host.send_queued_now(CHAT, &id).await.is_err());

    assert!(matches!(
        core.doc_host
            .finish_queued_message_edit(
                CHAT,
                &id,
                &lease_id,
                Finish::Commit {
                    expected_version: base_text_hash.clone(),
                    content: QueuedText {
                        text: "new text".into(),
                        attachments: None,
                    },
                },
            )
            .await
            .expect("finish edit"),
        FinishEditOutcome::Committed
    ));
    wait_for(
        || prompts.lock().unwrap().iter().any(|p| p == "new text"),
        "edited row to dispatch",
    )
    .await;
    assert!(!prompts.lock().unwrap().iter().any(|p| p == "old text"));

    let _ = harness.finish.send(DoneStatus::Completed);
    core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_editors_get_exactly_one_lease() {
    let (core, harness, prompts) = setup(SteeringMode::TurnBoundary).await;
    core.doc_host
        .queue_message(CHAT, "opening", Vec::new())
        .expect("queue opening");
    wait_for(
        || prompts.lock().unwrap().iter().any(|p| p == "opening"),
        "opening turn",
    )
    .await;
    let id = core
        .doc_host
        .queue_message(CHAT, "review me", Vec::new())
        .expect("queue row");

    let (a, b) = tokio::join!(
        core.doc_host
            .begin_queued_message_edit(CHAT, &id, "a", "view-a"),
        core.doc_host
            .begin_queued_message_edit(CHAT, &id, "b", "view-b"),
    );
    let outcomes = [a.unwrap(), b.unwrap()];
    assert_eq!(
        outcomes
            .iter()
            .filter(|outcome| matches!(outcome, BeginEditOutcome::Acquired { .. }))
            .count(),
        1
    );
    assert_eq!(
        outcomes
            .iter()
            .filter(|outcome| matches!(outcome, BeginEditOutcome::Locked { .. }))
            .count(),
        1
    );

    let _ = harness.finish.send(DoneStatus::Completed);
    core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn composer_edit_commits_attachments_in_place_and_cancel_preserves_them() {
    let (core, harness, prompts) = setup(SteeringMode::TurnBoundary).await;
    core.doc_host
        .queue_message(CHAT, "opening", Vec::new())
        .unwrap();
    wait_for(
        || prompts.lock().unwrap().iter().any(|p| p == "opening"),
        "opening turn",
    )
    .await;
    core.doc_host
        .queue_message(CHAT, "before", Vec::new())
        .unwrap();
    let id = core
        .doc_host
        .queue_message(CHAT, "original", vec!["old.png".into()])
        .unwrap();
    core.doc_host
        .queue_message(CHAT, "after", Vec::new())
        .unwrap();
    let BeginEditOutcome::Acquired {
        lease_id,
        base_text_hash,
        attachments,
        ..
    } = core
        .doc_host
        .begin_queued_message_edit(CHAT, &id, "desktop", "composer")
        .await
        .unwrap()
    else {
        panic!("edit must be acquired");
    };
    assert_eq!(attachments, vec!["old.png"]);
    let paths = vec!["new.png".to_string()];
    assert!(matches!(
        core.doc_host
            .finish_queued_message_edit(
                CHAT,
                &id,
                &lease_id,
                Finish::Commit {
                    expected_version: base_text_hash.clone(),
                    content: QueuedText {
                        text: "revised".into(),
                        attachments: Some(paths.clone()),
                    },
                },
            )
            .await
            .unwrap(),
        FinishEditOutcome::Committed
    ));
    assert_eq!(queue_texts(&core), vec!["before", "revised", "after"]);
    let BeginEditOutcome::Acquired {
        lease_id,
        attachments,
        ..
    } = core
        .doc_host
        .begin_queued_message_edit(CHAT, &id, "desktop", "composer")
        .await
        .unwrap()
    else {
        panic!("second edit must be acquired");
    };
    assert_eq!(attachments, paths);
    assert!(matches!(
        core.doc_host
            .finish_queued_message_edit(CHAT, &id, &lease_id, Finish::Cancel)
            .await
            .unwrap(),
        FinishEditOutcome::Cancelled
    ));
    let BeginEditOutcome::Acquired { attachments, .. } = core
        .doc_host
        .begin_queued_message_edit(CHAT, &id, "desktop", "composer")
        .await
        .unwrap()
    else {
        panic!("cancel must release the lease");
    };
    assert_eq!(attachments, paths);
    assert_eq!(queue_texts(&core), vec!["before", "revised", "after"]);
    let _ = harness.finish.send(DoneStatus::Completed);
    core.shutdown().await;
}

/// Send a Run the way the composer does before its busy state lands (or any
/// remote client): same runtime config as the live turn, new text.
fn run_like_the_live_turn(core: &EngineCore, message_id: &str, prompt: &str) {
    let mut request = core
        .sessions
        .last_request(CHAT)
        .expect("a live turn has a request");
    request.prompt = prompt.into();
    core.doc_host
        .queue_command(
            CHAT,
            SessionCommandPayload::Run {
                message_id: message_id.into(),
                request,
            },
        )
        .expect("queue run command");
}

/// An agent that reads input mid-turn still gets a plain send immediately.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_send_during_a_mid_turn_steerable_turn_steers_it_immediately() {
    let (core, harness, prompts) = setup(SteeringMode::StepBoundary).await;
    core.doc_host
        .queue_message(CHAT, "opening", Vec::new())
        .expect("queue opening");
    wait_for(|| prompts.lock().unwrap().len() == 1, "opening turn").await;

    run_like_the_live_turn(&core, "m-1", "steer me");
    wait_for(
        || prompts.lock().unwrap().iter().any(|p| p == "steer me"),
        "mid-turn delivery",
    )
    .await;
    assert!(queue_texts(&core).is_empty());
    assert_eq!(user_messages(&core), vec!["opening", "steer me"]);
    assert_eq!(harness.requests.lock().unwrap().len(), 1);
    let _ = harness.finish.send(DoneStatus::Completed);
    core.shutdown().await;
}

fn queue_ids(core: &EngineCore, chat: &str) -> Vec<String> {
    let rows = core
        .doc_host
        .open(chat)
        .unwrap()
        .doc()
        .read_queue()
        .unwrap();
    rows.into_iter().map(|row| row.id).collect()
}

/// The statuses of the turns that have ended, oldest first.
fn ended(
    events: &mut tokio::sync::broadcast::Receiver<zuse_engine::JournaledEvent>,
) -> Vec<DoneStatus> {
    let mut statuses = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let AgentEvent::Done { status, .. } = event.event {
            statuses.push(status);
        }
    }
    statuses
}

/// A send never stops the turn it cannot join. A message for a working
/// Intern whose agent reads messages only between turns waits as a queue row;
/// the turn finishes by itself and the message runs next. Stop still stops.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_send_into_a_working_intern_waits_for_the_turn_it_cannot_join() {
    let (core, harness, prompts) = setup(SteeringMode::TurnBoundary).await;
    let create = zuse_protocol::interns::parse_command(serde_json::json!({
        "commandId": "create", "internId": "release", "action": {"type": "create", "config": {
            "name": "Release", "purpose": "", "homeDeviceId": core.device_id,
            "repositories": [], "coordinatorModel": {"harness": "mock"},
            "workerDeviceId": core.device_id, "maxConcurrentWorkers": 1, "maxFollowups": 1
        }}
    }))
    .unwrap();
    let chat = core
        .interns
        .command(create)
        .unwrap()
        .unwrap()
        .coordinator_chat_id;
    core.doc_host.open(&chat).unwrap();
    let (_, mut events) = core.sessions.subscribe(&chat, 0).unwrap();
    let request: RunRequest = serde_json::from_value(serde_json::json!({
        "cwd": ".", "prompt": "opening", "sandbox": zuse_protocol::SandboxLevel::Auto
    }))
    .unwrap();
    core.sessions
        .dispatch(&chat, HarnessId::Mock, request, None)
        .await
        .unwrap();
    wait_for(|| prompts.lock().unwrap().len() == 1, "opening turn").await;
    wait_for(
        || core.chat_runtime.turn_in_flight(&chat),
        "a working Intern",
    )
    .await;

    core.doc_host
        .queue_command(
            &chat,
            SessionCommandPayload::Steer {
                prompt: "do this instead".into(),
                message_id: Some("m-1".into()),
            },
        )
        .unwrap();
    wait_for(|| queue_ids(&core, &chat) == ["m-1"], "the message to wait").await;
    assert!(core.chat_runtime.turn_in_flight(&chat), "the turn runs on");
    assert_eq!(ended(&mut events), [], "the send stopped nothing");
    assert_eq!(prompts.lock().unwrap().len(), 1);

    harness.finish.send(DoneStatus::Completed).unwrap();
    wait_for(|| prompts.lock().unwrap().len() == 2, "the next turn").await;
    assert!(prompts.lock().unwrap()[1].contains("do this instead"));
    assert!(queue_ids(&core, &chat).is_empty());
    assert_eq!(ended(&mut events), [DoneStatus::Completed]);

    // An explicit Stop still stops.
    wait_for(
        || core.chat_runtime.turn_in_flight(&chat),
        "the next turn working",
    )
    .await;
    assert!(core.sessions.interrupt(&chat).await.unwrap());
    wait_for(|| !core.chat_runtime.turn_in_flight(&chat), "Stop to stop").await;
    assert_eq!(harness.requests.lock().unwrap().len(), 2);
    core.shutdown().await;
}

/// A turn that takes no messages at all is not stopped by one either: a
/// send, a steer and a queued row asked to steer each wait, and run in that
/// order when the turn ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sends_into_a_turn_that_takes_no_messages_wait_and_run_in_order() {
    let (core, harness, prompts) = setup(SteeringMode::StepBoundary).await;
    harness
        .deaf
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let (_, mut events) = core.sessions.subscribe(CHAT, 0).unwrap();
    core.doc_host
        .queue_message(CHAT, "opening", Vec::new())
        .unwrap();
    wait_for(|| prompts.lock().unwrap().len() == 1, "opening turn").await;
    wait_for(|| core.chat_runtime.turn_in_flight(CHAT), "a running turn").await;

    let row = core.doc_host.queue_message(CHAT, "third", vec![]).unwrap();
    run_like_the_live_turn(&core, "m-1", "second");
    wait_for(|| queue_ids(&core, CHAT).len() == 2, "the send to wait").await;
    core.doc_host
        .queue_command(
            CHAT,
            SessionCommandPayload::Steer {
                prompt: "first".into(),
                message_id: Some("m-2".into()),
            },
        )
        .unwrap();
    wait_for(|| queue_ids(&core, CHAT).len() == 3, "the steer to wait").await;
    assert!(core.doc_host.send_queued_now(CHAT, &row).await.unwrap());
    assert_eq!(queue_texts(&core), ["first", "third", "second"]);
    assert!(core.chat_runtime.turn_in_flight(CHAT), "the turn runs on");
    assert_eq!(ended(&mut events), [], "no send stopped it");
    assert_eq!(*prompts.lock().unwrap(), ["opening"]);

    for turn in 2..=4 {
        harness.finish.send(DoneStatus::Completed).unwrap();
        wait_for(|| prompts.lock().unwrap().len() == turn, "the next turn").await;
    }
    assert_eq!(
        *prompts.lock().unwrap(),
        ["opening", "first", "third", "second"]
    );
    harness.finish.send(DoneStatus::Completed).unwrap();
    core.shutdown().await;
}
