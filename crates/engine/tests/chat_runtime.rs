//! The chat runtime's lifecycle, driven only through `ChatRuntime` the way the
//! cloud guest's mailbox drives it:
//! - an admitted run drains once and records its outcome, even when the
//!   admission is retried;
//! - a Stop sent right after a steer stops the turn (00560822);
//! - a held queue stays held across an engine restart;
//! - a Stop admitted while the computer is still preparing cancels the first
//!   message before it can start;
//! - an outside message (Slack, pull request, Intern) is one message and one
//!   turn however often it is delivered, context-only activity starts no
//!   turn and reaches the next one once, and archived or unattended chats
//!   are not woken;
//! - a message whose turn takes in another ends when that turn ends, as it
//!   ended;
//! - a person's message goes before the answer to an open question.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;

use zuse_doc::{
    MessageRole, SessionCommandEntry, SessionCommandPayload, SessionCommandStatus,
    SessionMessageEntry,
};
use zuse_engine::chat_runtime::{Delivered, Delivery, Wake};
use zuse_engine::execution_progress::State;
use zuse_engine::{EngineCore, EngineProfile, HarnessRegistry};
use zuse_protocol::pull_request_links::PullRequestEventKind;
use zuse_protocol::session_commands::CommandBasedOn;
use zuse_protocol::slack::MessageSource;
use zuse_protocol::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SteeringMode,
};
use zuse_providers::{Harness, HarnessError, RunControls};

const CHAT: &str = "chat-runtime";
const MAILBOX: &str = "cloud-mailbox:hmac-sha256:fixture";

/// A turn that runs until the test finishes it and takes steers mid-turn.
/// Every prompt it receives, run or steer, is recorded in order.
struct HeldHarness {
    finish: tokio::sync::broadcast::Sender<()>,
    prompts: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl Harness for HeldHarness {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Held"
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
        let finish = self.finish.subscribe();
        self.prompts.lock().unwrap().push(request.prompt.clone());
        let started = futures::stream::iter(vec![
            Ok(AgentEvent::SessionStarted {
                harness: HarnessId::Mock,
                model: "mock-1".into(),
                tools: vec![],
                cwd: request.cwd.clone(),
                session_id: "held-session".into(),
                assistant_message_id: format!("a-{}", request.prompt),
            }),
            Ok(AgentEvent::TextDelta {
                text: "working".into(),
            }),
        ]);
        // A turn that was told to break fails when it is finished.
        let done = |prompts: &Mutex<Vec<String>>| {
            let fails = prompts.lock().unwrap().iter().any(|p| p == "break");
            Ok(AgentEvent::Done {
                status: if fails {
                    DoneStatus::Errored
                } else {
                    DoneStatus::Completed
                },
                result: None,
                error: fails.then(|| "it broke".into()),
                session_id: Some("held-session".into()),
            })
        };
        let rest = futures::stream::unfold(
            (finish, controls.steering, self.prompts.clone(), false, None),
            move |(mut finish, mut steering, prompts, ended, says)| async move {
                if ended {
                    return None;
                }
                if let Some(text) = says {
                    let said = Ok(AgentEvent::TextDelta { text });
                    return Some((said, (finish, steering, prompts, false, None)));
                }
                let mut says = None;
                let (event, ended) = tokio::select! {
                    _ = finish.recv() => (done(&prompts), true),
                    steer = steering.recv() => match steer {
                        // An agent in the middle of a step: it has the
                        // message and has not read it.
                        Some(message) if message.prompt == "unread" => {
                            prompts.lock().unwrap().push(message.prompt);
                            (Ok(AgentEvent::TextDelta { text: "still".into() }), false)
                        }
                        Some(message) => {
                            says = Some(format!("now {}", message.prompt));
                            prompts.lock().unwrap().push(message.prompt);
                            (Ok(AgentEvent::Steered {
                                assistant_message_id: None,
                                next_assistant_message_id: Some(uuid::Uuid::new_v4().to_string()),
                                message_id: None,
                            }), false)
                        }
                        None => (done(&prompts), true),
                    },
                };
                Some((event, (finish, steering, prompts, ended, says)))
            },
        );
        Ok(started.chain(rest).boxed())
    }
}

struct Rig {
    core: EngineCore,
    prompts: Arc<Mutex<Vec<String>>>,
    finish: tokio::sync::broadcast::Sender<()>,
}

async fn start(path: &Path, preparing: bool) -> Rig {
    let (finish, _) = tokio::sync::broadcast::channel(16);
    let prompts = Arc::new(Mutex::new(Vec::new()));
    let agent = HeldHarness {
        finish: finish.clone(),
        prompts: prompts.clone(),
    };
    Rig {
        core: core_with(path, preparing, agent).await,
        prompts,
        finish,
    }
}

async fn core_with(path: &Path, preparing: bool, agent: impl Harness + 'static) -> EngineCore {
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(agent));
    let mut profile = EngineProfile::legacy_personal(path, "owner").with_durable_command_commits();
    if preparing {
        profile = profile.with_preparation_pending();
    }
    let core =
        EngineCore::assemble_with_profile(profile, Arc::new(registry), HarnessId::Mock, None)
            .expect("engine core assembles");
    if core.workspace.chat(CHAT).unwrap().is_none() {
        let client = zuse_rpc::memory_client(core.rpc_service());
        client
            .call(
                zuse_rpc::methods::MUTATE,
                serde_json::json!({
                    "op": "createChat",
                    "chatId": CHAT,
                    "deviceId": core.device_id,
                    "cwd": path,
                    "config": {"harness": "mock", "model": "fixture", "sandbox": "workspace-write"},
                }),
            )
            .await
            .expect("createChat");
        // Pre-titled, so the titler never sends the harness a prompt of its own.
        core.workspace.rename_chat(CHAT, "Pre-titled").unwrap();
    }
    core
}

fn run(message: &str, prompt: &str) -> SessionCommandPayload {
    SessionCommandPayload::Run {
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
    }
}

fn mailbox(
    id: &str,
    payload: SessionCommandPayload,
    based_on: Option<&str>,
) -> SessionCommandEntry {
    SessionCommandEntry {
        id: id.into(),
        payload,
        issued_by: MAILBOX.into(),
        issued_at: chrono::Utc::now().timestamp_millis(),
        based_on: based_on.map(|turn| CommandBasedOn {
            turn_id: Some(turn.into()),
            frontier: None,
        }),
        expires_at: Some(9_007_199_254_740_991),
        status: SessionCommandStatus::Pending,
        resolution: None,
    }
}

impl Rig {
    fn prompts(&self) -> Vec<String> {
        self.prompts.lock().unwrap().clone()
    }
    fn command(&self, id: &str) -> Option<SessionCommandEntry> {
        self.core
            .chat_runtime
            .reopen(CHAT)
            .unwrap()
            .doc()
            .read_commands()
            .unwrap()
            .into_iter()
            .find(|entry| entry.id == id)
    }
    fn entries(&self) -> Vec<SessionMessageEntry> {
        self.core
            .chat_runtime
            .reopen(CHAT)
            .unwrap()
            .doc()
            .read_entries()
            .unwrap()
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

/// A boundary the runtime is owed, asked for as the runtime asks: again each
/// time it is declined. `ExecutionAdmission::try_close_idle` declines while
/// any admitted operation is in flight, and the chat worker's routine queue
/// drain is one for a moment after a turn starts or ends. The runtime asks
/// again when the admission goes idle (`updates::retry`).
async fn granted(
    what: &str,
    mut ask: impl FnMut() -> Option<zuse_engine::chat_runtime::ParkedExecution>,
) -> zuse_engine::chat_runtime::ParkedExecution {
    let mut parked = None;
    wait_for(
        || {
            parked = ask();
            parked.is_some()
        },
        what,
    )
    .await;
    parked.unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_admitted_run_drains_once_and_records_its_outcome_across_a_retried_admission() {
    let dir = tempfile::tempdir().unwrap();
    let rig = start(dir.path(), false).await;
    let runtime = &rig.core.chat_runtime;
    let entry = mailbox("run-1", run("message-1", "do the thing"), None);

    runtime.admit(CHAT, entry.clone(), None).await.unwrap();
    runtime.drain(CHAT).await.unwrap();
    wait_for(|| !rig.prompts().is_empty(), "the admitted turn to start").await;
    assert!(runtime.turn_in_flight(CHAT));
    assert!(runtime.run_alive_at(CHAT).is_some());
    rig.finish.send(()).unwrap();
    wait_for(|| !runtime.turn_in_flight(CHAT), "the turn to finish").await;
    wait_for(
        || {
            rig.command("run-1")
                .is_some_and(|c| c.status != SessionCommandStatus::Pending)
        },
        "the run's outcome",
    )
    .await;
    assert_eq!(
        rig.command("run-1").unwrap().status,
        SessionCommandStatus::Applied
    );
    assert!(
        runtime
            .admitted(CHAT, "run-1", "hmac-sha256:fixture")
            .unwrap()
    );

    // The mailbox lost its receipt and delivers the same command again.
    runtime.admit(CHAT, entry, None).await.unwrap();
    runtime.drain(CHAT).await.unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(rig.prompts(), vec!["do the thing".to_owned()]);
    assert_eq!(
        rig.entries()
            .iter()
            .filter(|entry| entry.id == "message-1")
            .count(),
        1
    );
    rig.core.shutdown().await;
}

/// A turn that `first` started and `second` joined, both requests from Slack,
/// and what the engine reports of them.
struct Joined {
    rig: Rig,
    facts: Arc<Mutex<Vec<zuse_engine::execution_progress::Fact>>>,
}
const FIRST: &str = "cloud-slack-first-message";
const SECOND: &str = "cloud-slack-second-message";

impl Joined {
    async fn start(path: &Path, second: &str) -> Self {
        let rig = start(path, false).await;
        let facts = Arc::new(Mutex::new(Vec::new()));
        let observed = facts.clone();
        let runtime = &rig.core.chat_runtime;
        runtime
            .set_execution_observer(Arc::new(move |fact| {
                observed.lock().unwrap().push(fact.clone());
                Ok(())
            }))
            .unwrap();
        runtime
            .admit(CHAT, mailbox("run-1", run(FIRST, "long task"), None), None)
            .await
            .unwrap();
        wait_for(|| runtime.turn_in_flight(CHAT), "the turn to start").await;
        let steer = SessionCommandPayload::Steer {
            prompt: second.into(),
            message_id: Some(SECOND.into()),
        };
        runtime
            .admit(CHAT, mailbox("steer-1", steer, Some(FIRST)), None)
            .await
            .unwrap();
        let joined = Self { rig, facts };
        wait_for(
            || joined.states(SECOND) == [State::Running],
            "the second message to join",
        )
        .await;
        joined
    }
    fn states(&self, message: &str) -> Vec<State> {
        self.of(message).iter().map(|fact| fact.state).collect()
    }
    fn of(&self, message: &str) -> Vec<zuse_engine::execution_progress::Fact> {
        let facts = self.facts.lock().unwrap();
        facts
            .iter()
            .filter(|fact| fact.message_id == message)
            .cloned()
            .collect()
    }
    fn last(&self, message: &str) -> State {
        *self.states(message).last().unwrap()
    }
    async fn ends(&self) {
        let runtime = &self.rig.core.chat_runtime;
        wait_for(|| !runtime.turn_in_flight(CHAT), "the turn to end").await;
        wait_for(|| self.last(SECOND) != State::Running, "its report").await;
    }
}

/// INVARIANT MSG-30: a message whose turn takes in another one is not over: it
/// ends when that turn ends, as it ended. Each of the turn's requests from
/// Slack has all that was said from it on as its result.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_another_one_joins_ends_with_their_turn() {
    let dir = tempfile::tempdir().unwrap();
    let joined = Joined::start(dir.path(), "also do this").await;
    assert!(
        joined
            .states(FIRST)
            .iter()
            .all(|state| *state == State::Running),
        "nothing ended when the second message joined: {:?}",
        joined.states(FIRST)
    );
    let results = || {
        let handle = joined.rig.core.chat_runtime.reopen(CHAT).unwrap();
        handle.doc().slack_turn_results()
    };
    assert!(results().is_empty(), "no request has its result yet");
    // They are one turn: both are at the reply it writes now.
    let at = |message| {
        joined
            .of(message)
            .last()
            .unwrap()
            .assistant_message_id
            .clone()
    };
    assert_eq!(at(FIRST), at(SECOND));
    wait_for(
        || {
            joined.rig.entries().iter().any(|entry| {
                entry.parts.iter().any(
                    |p| matches!(p, zuse_model::MessagePart::Text { text, .. } if text == "now also do this"),
                )
            })
        },
        "the reply after the join",
    )
    .await;

    joined.rig.finish.send(()).unwrap();
    joined.ends().await;
    for message in [FIRST, SECOND] {
        let ended: Vec<State> = joined
            .states(message)
            .into_iter()
            .filter(|state| *state != State::Running)
            .collect();
        assert_eq!(ended, [State::Completed], "{message}");
    }
    wait_for(|| results().len() == 2, "both results").await;
    let results = results();
    assert_eq!(results[FIRST].text, "working\nnow also do this");
    assert_eq!(results[SECOND].text, "now also do this");
    assert_eq!(results[FIRST].completed_at, results[SECOND].completed_at);
    assert!(
        results
            .values()
            .all(|result| result.status == DoneStatus::Completed)
    );
    joined.rig.core.shutdown().await;
}

/// MSG-30: a joined turn that fails, fails for each of its messages.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_joined_turn_that_fails_fails_for_each_of_its_messages() {
    let dir = tempfile::tempdir().unwrap();
    let joined = Joined::start(dir.path(), "break").await;
    joined.rig.finish.send(()).unwrap();
    joined.ends().await;
    assert!(matches!(joined.last(FIRST), State::Failed(_)));
    assert_eq!(joined.last(FIRST), joined.last(SECOND));
    joined.rig.core.shutdown().await;
}

/// MSG-30: a person's Stop may name any message of the turn. It ends the turn,
/// and each of its messages as stopped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_that_names_either_message_of_a_joined_turn_stops_it() {
    for (command, message) in [("run-1", FIRST), ("steer-1", SECOND)] {
        let dir = tempfile::tempdir().unwrap();
        let joined = Joined::start(dir.path(), "also do this").await;
        let runtime = &joined.rig.core.chat_runtime;
        runtime.require_canonical_commands();
        runtime
            .bind_interrupt(CHAT, "stop-1", Some((command, message)))
            .unwrap();
        let stop = mailbox("stop-1", SessionCommandPayload::Interrupt {}, None);
        runtime.admit(CHAT, stop, None).await.unwrap();
        runtime.drain(CHAT).await.unwrap();
        joined.ends().await;
        assert_eq!(joined.last(FIRST), State::Cancelled, "stop of {message}");
        assert_eq!(joined.last(SECOND), State::Cancelled, "stop of {message}");
        joined.rig.core.shutdown().await;
    }
}

/// MSG-40: a Stop also cancels a message that was sent into the turn and that
/// the agent had not read yet, and says so. Unsaid, the server took it for a
/// message still on its way, and everything behind it waited.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_says_that_the_message_the_agent_had_not_read_is_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let rig = start(dir.path(), false).await;
    let facts = Arc::new(Mutex::new(Vec::new()));
    let observed = facts.clone();
    let runtime = &rig.core.chat_runtime;
    runtime.require_canonical_commands();
    runtime
        .set_execution_observer(Arc::new(move |fact| {
            let mut observed = observed.lock().unwrap();
            observed.push((fact.message_id.clone(), fact.state));
            Ok(())
        }))
        .unwrap();
    let first = mailbox("run-1", run(FIRST, "long task"), None);
    runtime.admit(CHAT, first, None).await.unwrap();
    wait_for(|| runtime.turn_in_flight(CHAT), "the turn to start").await;
    let steer = SessionCommandPayload::Steer {
        prompt: "unread".into(),
        message_id: Some(SECOND.into()),
    };
    let steer = mailbox("steer-1", steer, Some(FIRST));
    runtime.admit(CHAT, steer, None).await.unwrap();
    wait_for(
        || rig.prompts().iter().any(|prompt| prompt == "unread"),
        "the message to reach the agent",
    )
    .await;
    runtime
        .bind_interrupt(CHAT, "stop-1", Some(("run-1", FIRST)))
        .unwrap();
    let stop = mailbox("stop-1", SessionCommandPayload::Interrupt {}, None);
    runtime.admit(CHAT, stop, None).await.unwrap();
    runtime.drain(CHAT).await.unwrap();
    wait_for(|| !runtime.turn_in_flight(CHAT), "the Stop to end the turn").await;
    let said = |message: &str| -> Vec<State> {
        let facts = facts.lock().unwrap();
        let of = facts.iter().filter(|(id, _)| id == message);
        of.map(|(_, state)| *state).collect()
    };
    wait_for(|| !said(SECOND).is_empty(), "what became of the message").await;
    assert_eq!(said(SECOND), [State::Cancelled]);
    assert_eq!(said(FIRST).last(), Some(&State::Cancelled));
    assert_eq!(rig.prompts(), ["long task", "unread"], "nothing runs again");
    rig.core.shutdown().await;
}

/// 00560822: a Stop sent right after a steer was marked superseded, because
/// the steer's message made the Stop's target turn look over, and the chat
/// stayed Working.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_sent_right_after_a_steer_stops_the_turn() {
    let dir = tempfile::tempdir().unwrap();
    let rig = start(dir.path(), false).await;
    let runtime = &rig.core.chat_runtime;

    runtime
        .admit(
            CHAT,
            mailbox("run-1", run("message-1", "long task"), None),
            None,
        )
        .await
        .unwrap();
    wait_for(|| runtime.turn_in_flight(CHAT), "the turn to start").await;
    runtime
        .admit(
            CHAT,
            mailbox(
                "steer-1",
                SessionCommandPayload::Steer {
                    prompt: "also do this".into(),
                    message_id: Some("message-2".into()),
                },
                Some("message-1"),
            ),
            None,
        )
        .await
        .unwrap();
    wait_for(
        || rig.prompts().iter().any(|prompt| prompt == "also do this"),
        "the steer to reach the agent",
    )
    .await;
    wait_for(
        || {
            rig.entries()
                .iter()
                .any(|entry| entry.id == "message-2" && entry.role == MessageRole::User)
        },
        "the steer's message in the transcript",
    )
    .await;

    // The Stop was pressed while the first turn was on screen: its target
    // precedes the steer's message.
    runtime
        .admit(
            CHAT,
            mailbox(
                "stop-1",
                SessionCommandPayload::Interrupt {},
                Some("message-1"),
            ),
            None,
        )
        .await
        .unwrap();
    runtime.drain(CHAT).await.unwrap();
    wait_for(|| !runtime.turn_in_flight(CHAT), "the Stop to end the turn").await;
    wait_for(
        || rig.command("stop-1").unwrap().status != SessionCommandStatus::Pending,
        "the Stop's outcome",
    )
    .await;
    let stop = rig.command("stop-1").unwrap();
    assert_eq!(stop.status, SessionCommandStatus::Applied);
    assert_eq!(stop.resolution, None);
    rig.core.shutdown().await;
}

/// Rows waiting behind a turn when the computer pauses or archives must not
/// run when that turn ends, nor after the engine restarts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_queue_stays_held_across_an_engine_restart() {
    let dir = tempfile::tempdir().unwrap();
    {
        let rig = start(dir.path(), false).await;
        let runtime = &rig.core.chat_runtime;
        runtime
            .admit(
                CHAT,
                mailbox("run-1", run("message-1", "long task"), None),
                None,
            )
            .await
            .unwrap();
        wait_for(|| !rig.prompts().is_empty(), "the turn to start").await;
        rig.core
            .doc_host
            .queue_message(CHAT, "held message", Vec::new())
            .unwrap();
        runtime.pause(CHAT).unwrap();
        rig.finish.send(()).unwrap();
        wait_for(|| !runtime.turn_in_flight(CHAT), "the turn to end").await;
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(rig.prompts(), vec!["long task".to_owned()]);
        let swap = granted("held queued messages survive swaps", || {
            runtime.try_park_idle()
        })
        .await;
        runtime.resume(swap).unwrap();
        rig.core.shutdown().await;
    }

    let rig = start(dir.path(), false).await;
    let runtime = &rig.core.chat_runtime;
    let handle = runtime.reopen(CHAT).unwrap();
    assert!(handle.queue_paused());
    runtime.kick();
    runtime.drain(CHAT).await.unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(
        rig.prompts().is_empty(),
        "a held row was sent after restart"
    );
    let queued = handle.doc().read_queue().unwrap();
    assert_eq!(queued.len(), 1);

    // Held, not lost: an explicit send still delivers it.
    assert!(
        rig.core
            .doc_host
            .send_queued_now(CHAT, &queued[0].id)
            .await
            .unwrap()
    );
    wait_for(
        || {
            let prompts = rig.prompts();
            prompts.len() == 1 && prompts[0].ends_with("held message")
        },
        "the explicit send",
    )
    .await;
    rig.finish.send(()).unwrap();
    rig.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_admitted_while_preparing_cancels_the_first_message() {
    let dir = tempfile::tempdir().unwrap();
    let rig = start(dir.path(), true).await;
    let runtime = &rig.core.chat_runtime;
    runtime.require_canonical_commands();
    assert!(!runtime.preparation_ready());
    let facts = Arc::new(Mutex::new(Vec::new()));
    let observed = facts.clone();
    runtime
        .set_execution_observer(Arc::new(move |fact| {
            observed.lock().unwrap().push(fact.clone());
            Ok(())
        }))
        .unwrap();

    runtime
        .admit(
            CHAT,
            mailbox("run-1", run("message-1", "first message"), None),
            None,
        )
        .await
        .unwrap();
    runtime
        .bind_interrupt(CHAT, "stop-1", Some(("run-1", "message-1")))
        .unwrap();
    runtime
        .admit(
            CHAT,
            mailbox("stop-1", SessionCommandPayload::Interrupt {}, None),
            None,
        )
        .await
        .unwrap();
    runtime.drain(CHAT).await.unwrap();
    // The admission's own drain may be the one applying the Stop.
    wait_for(
        || rig.command("stop-1").unwrap().status == SessionCommandStatus::Applied,
        "the Stop to apply before preparation",
    )
    .await;
    assert_eq!(
        rig.command("run-1").unwrap().status,
        SessionCommandStatus::Pending,
        "the run waits for preparation"
    );

    runtime
        .complete_preparation(runtime.preparation_epoch())
        .unwrap();
    runtime.drain(CHAT).await.unwrap();
    wait_for(
        || {
            rig.command("run-1")
                .is_some_and(|c| c.status != SessionCommandStatus::Pending)
        },
        "the stopped run's outcome",
    )
    .await;
    // A cancelled turn, never a completed or failed one.
    assert_eq!(
        rig.command("run-1").unwrap().status,
        SessionCommandStatus::Applied
    );
    let run_facts: Vec<_> = facts
        .lock()
        .unwrap()
        .iter()
        .filter(|fact| fact.command_id.as_deref() == Some("run-1"))
        .map(|fact| fact.state)
        .collect();
    assert_eq!(run_facts, [State::Cancelled]);
    assert!(
        rig.prompts().is_empty(),
        "the stopped message reached the agent"
    );
    assert!(!runtime.turn_in_flight(CHAT));
    // It stays in the chat as the person wrote it: once the message is over,
    // the apps read its text from there.
    let entries = rig.entries();
    let kept: Vec<_> = entries.iter().map(|entry| entry.id.as_str()).collect();
    assert_eq!(kept, ["message-1"]);
    rig.core.shutdown().await;
}

fn outside(id: &str, text: &str, source: MessageSource, wake: Wake) -> Delivery {
    Delivery {
        id: id.into(),
        text: text.into(),
        instruction: Some("Handle it."),
        source: Some(source),
        wake,
        worktree: None,
    }
}

fn slack() -> MessageSource {
    MessageSource::Slack {
        text: "ship it".into(),
        author: Some("Ada".into()),
        channel: None,
    }
}

fn github() -> MessageSource {
    MessageSource::GitHub {
        text: "merged".into(),
        repository: "acme/app".into(),
        number: 7,
        url: "https://github.com/acme/app/pull/7".into(),
        event: PullRequestEventKind::Merged,
        author: None,
    }
}

impl Rig {
    fn runs_for(&self, id: &str) -> usize {
        self.core
            .chat_runtime
            .reopen(CHAT)
            .unwrap()
            .doc()
            .read_commands()
            .unwrap()
            .iter()
            .filter(|c| matches!(&c.payload, SessionCommandPayload::Run { message_id, .. } if message_id == id))
            .count()
    }
}

/// An inbox redelivers after a crash between delivering and acknowledging:
/// the second delivery must not write a second message or start a second
/// turn, and the message keeps its attribution.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_outside_message_delivered_twice_is_one_message_and_one_turn() {
    let dir = tempfile::tempdir().unwrap();
    let rig = start(dir.path(), false).await;
    let runtime = &rig.core.chat_runtime;
    let reply = outside("slack-1", "Reply from Ada", slack(), Wake::Always);
    assert_eq!(
        runtime.deliver(CHAT, reply.clone()).unwrap(),
        Delivered::Woke
    );
    wait_for(|| !rig.prompts().is_empty(), "the turn to start").await;
    assert_eq!(runtime.deliver(CHAT, reply).unwrap(), Delivered::Woke);
    runtime.drain(CHAT).await.unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;

    assert_eq!(
        rig.prompts(),
        vec!["Reply from Ada\n\nHandle it.".to_owned()]
    );
    assert_eq!(rig.runs_for("slack-1"), 1);
    let written: Vec<_> = rig
        .entries()
        .into_iter()
        .filter(|e| e.id == "slack-1")
        .collect();
    assert_eq!(written.len(), 1);
    assert!(written[0].parts.iter().any(|p| matches!(
        p,
        zuse_model::MessagePart::MessageSource { source, .. } if source.is_slack()
    )));
    rig.finish.send(()).unwrap();
    rig.core.shutdown().await;
}

/// A message runs with the chat's own access, whoever sent it: only a Full
/// access chat works without asking. (An Intern's chats never have that: their
/// turns are put on "Approve for me" as they start.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_outside_message_runs_with_the_chats_own_access() {
    let dir = tempfile::tempdir().unwrap();
    let rig = start(dir.path(), false).await;
    let runtime = &rig.core.chat_runtime;
    let mut config = rig.core.workspace.chat_config(CHAT).unwrap();
    for (sandbox, full) in [
        (SandboxLevel::DangerFullAccess, true),
        (SandboxLevel::Auto, false),
        (SandboxLevel::WorkspaceWrite, false),
    ] {
        config.sandbox = sandbox;
        rig.core.workspace.set_chat_config(CHAT, &config).unwrap();
        for (name, source) in [
            ("github", Some(github())),
            ("slack", Some(slack())),
            ("engine", None),
        ] {
            let id = format!("{name}-{sandbox:?}");
            let mut message = outside(&id, "look at this", github(), Wake::Always);
            message.source = source;
            assert_eq!(runtime.deliver(CHAT, message).unwrap(), Delivered::Woke);
            let commands = runtime.reopen(CHAT).unwrap().doc().read_commands().unwrap();
            let request = commands
                .iter()
                .find_map(|c| match &c.payload {
                    SessionCommandPayload::Run {
                        message_id,
                        request,
                    } if *message_id == id => Some(request.clone()),
                    _ => None,
                })
                .expect("the turn is queued");
            assert_eq!(request.sandbox, sandbox, "{id}");
            assert_eq!(request.auto_approve, full, "{id}");
        }
    }
    wait_for(|| !rig.prompts().is_empty(), "the turn to start").await;
    rig.finish.send(()).unwrap();
    rig.core.shutdown().await;
}

/// An archived chat never wakes for activity that asks politely (it is
/// kept as context), refuses a message that must start a turn (the sender
/// retries), and a source that keeps talking with nobody answering stops
/// waking the chat.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn archived_and_unattended_chats_are_not_woken() {
    let dir = tempfile::tempdir().unwrap();
    let rig = start(dir.path(), false).await;
    let runtime = &rig.core.chat_runtime;
    let followed = Wake::WhileFollowed { recent: None };

    rig.core.workspace.set_chat_archived(CHAT, true).unwrap();
    let review = outside("github-1", "bob reviewed", github(), followed);
    assert_eq!(runtime.deliver(CHAT, review).unwrap(), Delivered::Kept);
    let reply = outside("slack-1", "Reply from Ada", slack(), Wake::Always);
    assert!(runtime.deliver(CHAT, reply).is_err());
    assert_eq!(rig.runs_for("github-1") + rig.runs_for("slack-1"), 0);

    rig.core.workspace.set_chat_archived(CHAT, false).unwrap();
    // The refused reply was still written, so ten more from this source.
    for i in 2..12 {
        let note = outside(
            &format!("github-{i}"),
            "more activity",
            github(),
            Wake::Never,
        );
        runtime.deliver(CHAT, note).unwrap();
    }
    let review = outside("github-12", "bob reviewed again", github(), followed);
    assert_eq!(runtime.deliver(CHAT, review).unwrap(), Delivered::Kept);
    let from_slack = outside("slack-2", "Reply from Ada", slack(), followed);
    assert_eq!(
        runtime.deliver(CHAT, from_slack).unwrap(),
        Delivered::Woke,
        "another source's messages count as a person"
    );
    wait_for(|| !rig.prompts().is_empty(), "the turn to start").await;
    rig.finish.send(()).unwrap();
    rig.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn update_boundary_excludes_live_turn_and_replays_message_arriving_during_swap_once() {
    let dir = tempfile::tempdir().unwrap();
    let rig = start(dir.path(), false).await;
    let runtime = &rig.core.chat_runtime;
    runtime
        .admit(
            CHAT,
            mailbox("before-swap", run("before-message", "before"), None),
            None,
        )
        .await
        .unwrap();
    runtime.drain(CHAT).await.unwrap();
    wait_for(|| !rig.prompts().is_empty(), "first turn").await;
    assert!(
        runtime.try_park_idle().is_none(),
        "a live turn excludes every swap"
    );
    assert!(runtime.any_working(), "a working turn is work");
    assert!(
        runtime.try_park_for_cli(&[HarnessId::Mock]).is_none(),
        "a working turn holds its own agent's CLI adoption"
    );
    // What is asserted is that the working turn itself never holds another
    // agent's adoption: it is still working when the boundary is granted.
    let other = granted("another agent's working turn holds no CLI adoption", || {
        runtime.try_park_for_cli(&[HarnessId::Codex])
    })
    .await;
    assert!(runtime.any_working(), "the turn is still working");
    runtime.resume(other).unwrap();
    rig.finish.send(()).unwrap();
    wait_for(|| !runtime.turn_in_flight(CHAT), "idle boundary").await;
    assert!(!runtime.any_working());
    wait_for(
        || {
            rig.command("before-swap")
                .is_some_and(|c| c.status == SessionCommandStatus::Applied)
        },
        "first durable outcome",
    )
    .await;
    let parked = granted("idle swap", || runtime.try_park_idle()).await;
    let arriving = mailbox("during-swap", run("during-message", "during"), None);
    assert!(runtime.admit(CHAT, arriving.clone(), None).await.is_err());
    assert!(
        rig.command("during-swap").is_none(),
        "closed admission cannot partially deliver"
    );
    runtime.resume(parked).unwrap();
    // The mailbox retains and retries the very same envelope after the
    // bounded swap; duplicate acknowledgements cannot cause a second turn.
    runtime.admit(CHAT, arriving.clone(), None).await.unwrap();
    runtime.drain(CHAT).await.unwrap();
    wait_for(|| rig.prompts().len() == 2, "message arriving during swap").await;
    runtime.admit(CHAT, arriving, None).await.unwrap();
    rig.finish.send(()).unwrap();
    wait_for(|| !runtime.turn_in_flight(CHAT), "second completion").await;
    assert_eq!(rig.prompts(), vec!["before", "during"]);
    assert_eq!(
        rig.entries()
            .iter()
            .filter(|e| e.id == "during-message")
            .count(),
        1
    );
    rig.core.shutdown().await;
}

/// Even an idle hint racing the queue drainer cannot let an update overtake
/// work that is already runnable on the current CLI.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn runnable_follow_up_starts_before_any_update_swap() {
    let dir = tempfile::tempdir().unwrap();
    let rig = start(dir.path(), false).await;
    let runtime = &rig.core.chat_runtime;
    runtime
        .admit(
            CHAT,
            mailbox("first", run("first-message", "first"), None),
            None,
        )
        .await
        .unwrap();
    wait_for(|| rig.prompts().len() == 1, "first turn").await;
    rig.core
        .doc_host
        .queue_message(CHAT, "follow-up", Vec::new())
        .unwrap();
    rig.finish.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while rig.prompts().len() < 2 {
            assert!(
                runtime.try_park_idle().is_none(),
                "the runnable follow-up must win the idle boundary"
            );
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(rig.prompts()[1].ends_with("follow-up"));
    assert!(
        runtime.try_park_idle().is_none(),
        "follow-up is now executing"
    );
    rig.finish.send(()).unwrap();
    rig.core.shutdown().await;
}

#[tokio::test]
async fn pending_doc_run_excludes_update_swap() {
    let dir = tempfile::tempdir().unwrap();
    let rig = start(dir.path(), true).await;
    let handle = rig.core.chat_runtime.reopen(CHAT).unwrap();
    handle
        .doc()
        .queue_command(&mailbox("pending", run("pending-message", "pending"), None))
        .unwrap();
    assert!(!rig.core.chat_runtime.any_active());
    assert!(rig.core.chat_runtime.try_park_idle().is_none());
    handle
        .doc()
        .set_command_status("pending", SessionCommandStatus::Cancelled, None)
        .unwrap();
    let swap = granted("cancelled commands are not runnable", || {
        rig.core.chat_runtime.try_park_idle()
    })
    .await;
    rig.core.chat_runtime.resume(swap).unwrap();
    rig.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn review_gated_local_queue_does_not_exclude_update_swap() {
    let dir = tempfile::tempdir().unwrap();
    let rig = start(dir.path(), false).await;
    let runtime = &rig.core.chat_runtime;
    runtime
        .admit(
            CHAT,
            mailbox("first", run("first-message", "first"), None),
            None,
        )
        .await
        .unwrap();
    wait_for(|| rig.prompts().len() == 1, "first turn").await;
    let id = rig
        .core
        .doc_host
        .queue_message(CHAT, "review-held", Vec::new())
        .unwrap();
    let handle = runtime.reopen(CHAT).unwrap();
    handle
        .doc()
        .set_queued_delivery_gate(
            &id,
            Some(
                &zuse_protocol::chat_queue::QueueDeliveryGate::ReviewRequired {
                    previous_lease_id: "review".into(),
                    owner_device_id: "owner".into(),
                    since_ms: 1,
                    base_text_hash: "review".into(),
                },
            ),
        )
        .unwrap();
    rig.finish.send(()).unwrap();
    wait_for(|| !runtime.any_active(), "first turn ended").await;
    let swap = granted("review-held followers survive the swap", || {
        runtime.try_park_idle()
    })
    .await;
    runtime.resume(swap).unwrap();
    assert_eq!(rig.prompts().len(), 1);
    rig.core.shutdown().await;
}

/// Ends its turn at once and stays for the next message, noting whether the
/// chat already says it works when that message reaches it.
struct StayingHarness {
    works: Arc<std::sync::OnceLock<zuse_engine::chat_runtime::ChatRuntime>>,
    seen: Arc<Mutex<Vec<bool>>>,
}

#[async_trait]
impl Harness for StayingHarness {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Staying"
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
        mut controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let (works, seen) = (self.works.clone(), self.seen.clone());
        let (tx, rx) = tokio::sync::mpsc::channel(16);
        let done = || {
            Ok(AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: Some("staying-session".into()),
            })
        };
        tokio::spawn(async move {
            let _ = tx
                .send(Ok(AgentEvent::SessionStarted {
                    harness: HarnessId::Mock,
                    model: "mock-1".into(),
                    tools: vec![],
                    cwd: request.cwd.clone(),
                    session_id: "staying-session".into(),
                    assistant_message_id: uuid::Uuid::new_v4().to_string(),
                }))
                .await;
            let _ = tx.send(done()).await;
            while let Some(message) = controls.steering.recv().await {
                let working = works.get().unwrap().turn_in_flight(CHAT);
                seen.lock().unwrap().push(working);
                let _ = tx
                    .send(Ok(AgentEvent::Steered {
                        assistant_message_id: None,
                        next_assistant_message_id: Some(uuid::Uuid::new_v4().to_string()),
                        message_id: message.message_id,
                    }))
                    .await;
                let _ = tx.send(done()).await;
            }
        });
        Ok(futures::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|event| (event, rx))
        })
        .boxed())
    }
}

/// INVARIANT SILENT-10: a chat says it works before the agent gets the message.
/// Said after, "working" hid the question the agent asked at once, which a
/// shutdown then cancelled, and could outlast a turn that had already ended.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_says_it_works_before_the_agent_gets_the_message() {
    let dir = tempfile::tempdir().unwrap();
    let (works, seen) = <(Arc<std::sync::OnceLock<_>>, Arc<Mutex<Vec<bool>>>)>::default();
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(StayingHarness {
        works: works.clone(),
        seen: seen.clone(),
    }));
    let core = EngineCore::assemble_with_profile(
        EngineProfile::legacy_personal(dir.path(), "owner"),
        Arc::new(registry),
        HarnessId::Mock,
        None,
    )
    .expect("engine core assembles");
    let runtime = &core.chat_runtime;
    assert!(works.set(runtime.clone()).is_ok());
    zuse_rpc::memory_client(core.rpc_service())
        .call(
            zuse_rpc::methods::MUTATE,
            serde_json::json!({
                "op": "createChat",
                "chatId": CHAT,
                "deviceId": core.device_id,
                "cwd": dir.path(),
                "config": {"harness": "mock", "model": "fixture", "sandbox": "workspace-write"},
            }),
        )
        .await
        .expect("createChat");
    core.workspace.rename_chat(CHAT, "Pre-titled").unwrap();
    for n in 0..5 {
        let command = mailbox(
            &format!("run-{n}"),
            run(&format!("message-{n}"), "go on"),
            None,
        );
        runtime.admit(CHAT, command, None).await.unwrap();
        runtime.drain(CHAT).await.unwrap();
        // The first message starts the agent; each later one reaches it.
        wait_for(
            || seen.lock().unwrap().len() == n && !runtime.turn_in_flight(CHAT),
            "the message's turn",
        )
        .await;
    }
    assert_eq!(*seen.lock().unwrap(), [true; 4]);
    core.shutdown().await;
}

/// Asks one question on its first turn and waits for the answer until the
/// process ends. Every later turn (the answer resuming the conversation)
/// replies and completes. Records each turn's request.
struct AskingHarness {
    requests: Arc<Mutex<Vec<RunRequest>>>,
    /// The cards the first turn waits on, each its own request.
    cards: Vec<zuse_protocol::UserInputQuestion>,
    /// Another message joins the first turn before it asks.
    joins: bool,
}

#[async_trait]
impl Harness for AskingHarness {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Asking"
    }
    fn supports_steering(&self) -> bool {
        self.joins
    }
    fn steering_mode(&self) -> SteeringMode {
        if self.joins {
            SteeringMode::StepBoundary
        } else {
            SteeringMode::TurnBoundary
        }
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
        mut controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let first = self.requests.lock().unwrap().is_empty();
        self.requests.lock().unwrap().push(request.clone());
        let requests = self.requests.clone();
        let cards = self.cards.clone();
        let joins = self.joins;
        let (tx, rx) = tokio::sync::mpsc::channel::<Result<AgentEvent, HarnessError>>(16);
        // The engine asks for the next event once it has read the last; a
        // real agent asks nothing before that.
        let started = Arc::new(tokio::sync::Notify::new());
        let read = started.clone();
        tokio::spawn(async move {
            let _ = tx
                .send(Ok(AgentEvent::SessionStarted {
                    harness: HarnessId::Mock,
                    model: "mock-1".into(),
                    tools: vec![],
                    cwd: request.cwd.clone(),
                    session_id: "asking-session".into(),
                    assistant_message_id: uuid::Uuid::new_v4().to_string(),
                }))
                .await;
            started.notified().await;
            if first && joins && controls.steering.recv().await.is_some() {
                let _ = tx
                    .send(Ok(AgentEvent::Steered {
                        assistant_message_id: None,
                        next_assistant_message_id: Some(uuid::Uuid::new_v4().to_string()),
                        message_id: None,
                    }))
                    .await;
                // It asks once the engine has taken the join in.
                started.notified().await;
            }
            if first {
                // The agent waits on its question; only the process ending
                // stops it. An answer here is one nobody gave: it counts as
                // a turn of its own, which the tests refuse.
                let mut asked = Vec::new();
                for card in cards {
                    asked.push((controls.request_input)(vec![card]));
                }
                for answered in asked {
                    if answered.await.is_ok() {
                        requests.lock().unwrap().push(request.clone());
                    }
                }
                std::future::pending::<()>().await;
            }
            let _ = tx
                .send(Ok(AgentEvent::TextDelta {
                    text: "starting here".into(),
                }))
                .await;
            let _ = tx
                .send(Ok(AgentEvent::Done {
                    status: DoneStatus::Completed,
                    result: None,
                    error: None,
                    session_id: Some("asking-session".into()),
                }))
                .await;
        });
        Ok(futures::stream::unfold((rx, 0), move |(mut rx, seen)| {
            let read = read.clone();
            async move {
                if seen >= 1 {
                    read.notify_one();
                }
                rx.recv().await.map(|event| (event, (rx, seen + 1)))
            }
        })
        .boxed())
    }
}

fn question(id: &str, text: &str) -> zuse_protocol::UserInputQuestion {
    zuse_protocol::UserInputQuestion {
        approval_prompt: None,
        approval: None,
        id: id.into(),
        header: "Start".into(),
        question: text.into(),
        options: vec!["here".into(), "there".into()],
        prefill: None,
        multiline: false,
        multi_select: false,
        takes_files: false,
    }
}

fn asking_core(path: &Path, requests: Arc<Mutex<Vec<RunRequest>>>) -> EngineCore {
    asking_core_with(
        path,
        requests,
        vec![question("q1", "Where should we start?")],
        true,
        false,
    )
}

fn asking_core_with(
    path: &Path,
    requests: Arc<Mutex<Vec<RunRequest>>>,
    cards: Vec<zuse_protocol::UserInputQuestion>,
    cloud: bool,
    joins: bool,
) -> EngineCore {
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(AskingHarness {
        requests,
        cards,
        joins,
    }));
    let profile = EngineProfile::legacy_personal(path, "owner")
        .with_durable_command_commits()
        .with_managed_recovery();
    let core =
        EngineCore::assemble_with_profile(profile, Arc::new(registry), HarnessId::Mock, None)
            .expect("engine core assembles");
    if cloud {
        core.chat_runtime.require_canonical_commands();
    }
    core
}

fn open_question(entries: &[SessionMessageEntry]) -> Option<String> {
    entries.iter().find_map(|e| {
        e.parts.iter().find_map(|p| match p {
            zuse_model::MessagePart::Input {
                request_id,
                resolved: false,
                ..
            } => Some(request_id.clone()),
            _ => None,
        })
    })
}

fn answer(id: &str, request_id: &str) -> SessionCommandEntry {
    mailbox(
        id,
        SessionCommandPayload::RespondInput {
            request_id: request_id.into(),
            answers: vec![zuse_protocol::UserInputAnswer {
                question_id: "q1".into(),
                labels: vec!["here".into()],
                attachments: Vec::new(),
            }],
        },
        None,
    )
}

/// INVARIANT UPD-17 (2026-12-21: an Intern question held a staged runtime
/// update on a paying team's computer until someone restarted its
/// supervisor by hand): a turn waiting only for the answer to a question
/// does not hold the in-place runtime update. The update carries the
/// question across its restart: nothing in the transcript says it failed,
/// the question stays open, the answer that arrives during the swap waits in
/// the mailbox, and on the restarted runtime it resumes the same message's
/// conversation exactly once, however often it is delivered.
#[test]
fn update_carries_a_question_and_its_answer_resumes_the_turn_once() {
    a_question_outlives_its_process(
        "update_carries_a_question_and_its_answer_resumes_the_turn_once",
        Ending::Update,
    );
}

/// INVARIANT ZAP-52 (2026-12-22, fast flow 15 on computers that sleep without
/// their memory): shutting the engine down never answers a question for the
/// user. The question stays open, its turn is not reported over, and on the
/// next start the user's answer resumes that turn exactly once.
#[test]
fn a_shutdown_keeps_a_question_and_its_answer_resumes_the_turn_once() {
    a_question_outlives_its_process(
        "a_shutdown_keeps_a_question_and_its_answer_resumes_the_turn_once",
        Ending::Shutdown,
    );
}

/// How the process that asked ends.
#[derive(Clone, Copy, PartialEq)]
enum Ending {
    Update,
    Shutdown,
}

/// The update's boundary, asked for as the runtime asks.
async fn parked_for_update(
    runtime: &zuse_engine::chat_runtime::ChatRuntime,
) -> zuse_engine::chat_runtime::ParkedExecution {
    granted("the update to carry the waiting question", || {
        runtime.try_park_for_update()
    })
    .await
}

/// What the process that asked leaves for the one after it: the question's
/// request id, the answer its mailbox still holds, and what its agent was sent.
type Left = (String, SessionCommandEntry, Vec<RunRequest>);
const OLD_PROCESS: &str = "ZUSE_TEST_OLD_PROCESS";
const LEFT: &str = "left.json";

/// Run `test` in a process of its own, up to where that process ends. An
/// update replaces the process at once. Ending its tasks one by one instead
/// let a dying one record that the agent had stopped.
fn old_process(test: &str, dir: &Path) -> Left {
    let old = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env(OLD_PROCESS, dir)
        .output()
        .unwrap();
    let left = std::fs::read(dir.join(LEFT)).unwrap_or_else(|_| {
        panic!(
            "the old process failed first:\n{}{}",
            String::from_utf8_lossy(&old.stdout),
            String::from_utf8_lossy(&old.stderr)
        )
    });
    serde_json::from_slice(&left).unwrap()
}

/// End this process where it stands: nothing in it runs after this.
fn end_process(dir: &Path, left: &Left) -> ! {
    std::fs::write(dir.join(LEFT), serde_json::to_vec(left).unwrap()).unwrap();
    std::process::abort()
}

fn ask_and_end(dir: &Path, ending: Ending) -> ! {
    let requests: Arc<Mutex<Vec<RunRequest>>> = Default::default();
    let before = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    before.block_on(async {
        let core = asking_core(dir, requests.clone());
        let rig = Rig {
            core,
            prompts: Default::default(),
            finish: tokio::sync::broadcast::channel(1).0,
        };
        let client = zuse_rpc::memory_client(rig.core.rpc_service());
        client
            .call(
                zuse_rpc::methods::MUTATE,
                serde_json::json!({
                    "op": "createChat",
                    "chatId": CHAT,
                    "deviceId": rig.core.device_id,
                    "cwd": dir,
                    "config": {"harness": "mock", "model": "fixture", "sandbox": "workspace-write"},
                }),
            )
            .await
            .expect("createChat");
        rig.core.workspace.rename_chat(CHAT, "Pre-titled").unwrap();
        let runtime = &rig.core.chat_runtime;
        runtime
            .admit(
                CHAT,
                mailbox("ask", run("ask-message", "plan the work"), None),
                None,
            )
            .await
            .unwrap();
        runtime.drain(CHAT).await.unwrap();
        wait_for(|| open_question(&rig.entries()).is_some(), "the question").await;
        wait_for(
            || {
                rig.core.sessions.session_status(CHAT).map(|s| s.status)
                    == Some(zuse_protocol::SessionStatus::AwaitingInput)
            },
            "the turn to wait for its answer",
        )
        .await;
        let request_id = open_question(&rig.entries()).unwrap();
        assert!(runtime.turn_in_flight(CHAT));
        if ending == Ending::Shutdown {
            let facts = Arc::new(Mutex::new(Vec::new()));
            let observed = facts.clone();
            // That it waits may be reported a moment after it does.
            runtime
                .set_execution_observer(Arc::new(move |fact| {
                    if fact.state != State::WaitingInput {
                        observed.lock().unwrap().push(fact.state);
                    }
                    Ok(())
                }))
                .unwrap();
            rig.core.shutdown().await;
            assert_eq!(
                open_question(&rig.entries()).as_deref(),
                Some(request_id.as_str()),
                "the question is still open on the computer that is off"
            );
            assert_eq!(
                *facts.lock().unwrap(),
                [],
                "the turn is not reported over: it still waits"
            );
            assert_eq!(
                runtime.carried_question_message(CHAT).as_deref(),
                Some("ask-message")
            );
            let left = (
                request_id.clone(),
                answer("answer", &request_id),
                requests.lock().unwrap().clone(),
            );
            end_process(dir, &left);
        }
        assert!(
            runtime.try_park_idle().is_none(),
            "an idle boundary still waits for the answer"
        );
        assert!(
            !runtime.update_would_interrupt(),
            "a question waiting for its answer does not hold the update"
        );
        let swap = parked_for_update(runtime).await;
        // An update that does not happen leaves the live turn as it was.
        runtime.resume(swap).unwrap();
        assert_eq!(runtime.carried_question_message(CHAT), None);
        let _swap = parked_for_update(runtime).await;
        assert_eq!(
            runtime.carried_question_message(CHAT).as_deref(),
            Some("ask-message")
        );
        // The answer arrives during the swap: closed admission refuses it
        // whole, and the mailbox keeps it for the restarted runtime.
        let delivered = answer("answer", &request_id);
        assert!(runtime.admit(CHAT, delivered.clone(), None).await.is_err());
        let left = (request_id, delivered, requests.lock().unwrap().clone());
        end_process(dir, &left)
    })
}

fn a_question_outlives_its_process(test: &str, ending: Ending) {
    if let Some(dir) = std::env::var_os(OLD_PROCESS) {
        ask_and_end(Path::new(&dir), ending);
    }
    let dir = tempfile::tempdir().unwrap();
    let (request_id, delivered, asked) = old_process(test, dir.path());
    let requests = Arc::new(Mutex::new(asked));

    let after = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    after.block_on(async {
        let core = asking_core(dir.path(), requests.clone());
        let facts = Arc::new(Mutex::new(Vec::new()));
        let observed = facts.clone();
        core.chat_runtime
            .set_execution_observer(Arc::new(move |fact| {
                observed.lock().unwrap().push(fact.clone());
                Ok(())
            }))
            .unwrap();
        let rig = Rig {
            core,
            prompts: Default::default(),
            finish: tokio::sync::broadcast::channel(1).0,
        };
        let runtime = &rig.core.chat_runtime;
        let entries = rig.entries();
        assert_eq!(
            open_question(&entries).as_deref(),
            Some(request_id.as_str()),
            "the question stays open across the update"
        );
        assert!(
            !entries.iter().any(|e| e
                .parts
                .iter()
                .any(|p| matches!(p, zuse_model::MessagePart::Error { .. }))),
            "nothing says the turn failed"
        );
        assert!(
            !entries
                .iter()
                .any(|e| e.status == Some(zuse_model::MessageStatus::Streaming)),
            "no reply streams without an agent"
        );
        assert!(!runtime.turn_in_flight(CHAT));
        assert!(!runtime.update_would_interrupt());

        // The mailbox delivers the answer again, twice.
        for _ in 0..2 {
            runtime
                .admit(CHAT, delivered.clone(), None)
                .await
                .unwrap();
            runtime.drain(CHAT).await.unwrap();
        }
        wait_for(
            || {
                rig.command("answer")
                    .is_some_and(|c| c.status != SessionCommandStatus::Pending)
            },
            "the answer's outcome",
        )
        .await;
        wait_for(
            || {
                rig.entries().iter().any(|e| {
                    e.status == Some(zuse_model::MessageStatus::Complete)
                        && e.parts.iter().any(|p| {
                            matches!(p, zuse_model::MessagePart::Text { text, .. } if text == "starting here")
                        })
                })
            },
            "the resumed turn's reply",
        )
        .await;
        wait_for(|| !runtime.turn_in_flight(CHAT), "the resumed turn to end").await;
        assert_eq!(
            rig.command("answer").unwrap().status,
            SessionCommandStatus::Applied
        );
        {
            let requests = requests.lock().unwrap();
            assert_eq!(requests.len(), 2, "one question, one resumed turn");
            assert!(
                requests[1]
                    .prompt
                    .contains("Where should we start? — here"),
                "the agent gets the answer: {}",
                requests[1].prompt
            );
            assert_eq!(
                requests[1].resume.as_deref(),
                Some("asking-session"),
                "the answer continues the agent's conversation"
            );
        }
        assert_eq!(open_question(&rig.entries()), None);
        assert_eq!(
            rig.entries()
                .iter()
                .filter(|e| e.role == MessageRole::User)
                .count(),
            1,
            "the answer adds no message of its own"
        );
        // The resumed turn reports under the message that asked, which the
        // server still shows as waiting for its answer.
        let states: Vec<State> = facts
            .lock()
            .unwrap()
            .iter()
            .filter(|f| f.message_id == "ask-message")
            .map(|f| f.state)
            .collect();
        assert!(states.contains(&State::Running), "{states:?}");
        assert_eq!(states.last(), Some(&State::Completed), "{states:?}");

        // A second answer to the same question finds nothing to resume.
        runtime
            .admit(CHAT, answer("answer-again", &request_id), None)
            .await
            .unwrap();
        runtime.drain(CHAT).await.unwrap();
        wait_for(
            || {
                rig.command("answer-again")
                    .is_some_and(|c| c.status != SessionCommandStatus::Pending)
            },
            "the second answer's outcome",
        )
        .await;
        assert_eq!(
            rig.command("answer-again").unwrap().status,
            SessionCommandStatus::Rejected
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(requests.lock().unwrap().len(), 2);
        assert_eq!(runtime.carried_question_message(CHAT), None);
        rig.core.shutdown().await;
    });
}

/// A wait the answer cannot bring back still holds the update: here the
/// agent's conversation never started, so nothing could resume it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_without_a_resumable_conversation_still_holds_the_update() {
    struct Unresumable;
    #[async_trait]
    impl Harness for Unresumable {
        fn id(&self) -> HarnessId {
            HarnessId::Mock
        }
        fn display_name(&self) -> &str {
            "Unresumable"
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
            let (tx, rx) = tokio::sync::mpsc::channel::<Result<AgentEvent, HarnessError>>(1);
            tokio::spawn(async move {
                let _tx = tx;
                let _ = (controls.request_input)(vec![zuse_protocol::UserInputQuestion {
                    approval_prompt: None,
                    approval: None,
                    id: "q1".into(),
                    header: "Start".into(),
                    question: "Where should we start?".into(),
                    options: vec!["here".into()],
                    prefill: None,
                    multiline: false,
                    multi_select: false,
                    takes_files: false,
                }])
                .await;
                std::future::pending::<()>().await;
            });
            Ok(futures::stream::unfold(rx, |mut rx| async move {
                rx.recv().await.map(|event| (event, rx))
            })
            .boxed())
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(Unresumable));
    let profile =
        EngineProfile::legacy_personal(dir.path(), "owner").with_durable_command_commits();
    let core =
        EngineCore::assemble_with_profile(profile, Arc::new(registry), HarnessId::Mock, None)
            .unwrap();
    let client = zuse_rpc::memory_client(core.rpc_service());
    client
        .call(
            zuse_rpc::methods::MUTATE,
            serde_json::json!({
                "op": "createChat",
                "chatId": CHAT,
                "deviceId": core.device_id,
                "cwd": dir.path(),
                "config": {"harness": "mock", "model": "fixture", "sandbox": "workspace-write"},
            }),
        )
        .await
        .unwrap();
    core.workspace.rename_chat(CHAT, "Pre-titled").unwrap();
    let runtime = &core.chat_runtime;
    runtime
        .admit(
            CHAT,
            mailbox("ask", run("ask-message", "plan the work"), None),
            None,
        )
        .await
        .unwrap();
    runtime.drain(CHAT).await.unwrap();
    wait_for(
        || {
            core.sessions.session_status(CHAT).map(|s| s.status)
                == Some(zuse_protocol::SessionStatus::AwaitingInput)
        },
        "the turn to wait for its answer",
    )
    .await;
    assert!(!runtime.any_working(), "waiting is not work");
    assert!(runtime.update_would_interrupt());
    assert!(runtime.try_park_for_update().is_none());
    assert_eq!(runtime.carried_question_message(CHAT), None);
    core.shutdown().await;
}

/// A turn that asked `cards`, its engine shut down and started again.
struct Restarted {
    rig: Rig,
    requests: Arc<Mutex<Vec<RunRequest>>>,
    /// What the turn reported while the first engine shut down.
    ended: Vec<State>,
    /// What the restarted engine reports.
    facts: Arc<Mutex<Vec<zuse_engine::execution_progress::Fact>>>,
    /// The cards' request ids, in the order asked.
    cards: Vec<String>,
}

fn input_cards(entries: &[SessionMessageEntry], open_only: bool) -> Vec<String> {
    entries
        .iter()
        .flat_map(|e| &e.parts)
        .filter_map(|p| match p {
            zuse_model::MessagePart::Input {
                request_id,
                resolved,
                ..
            } if !open_only || !resolved => Some(request_id.clone()),
            _ => None,
        })
        .collect()
}

async fn restarted_with(dir: &Path, cards: Vec<zuse_protocol::UserInputQuestion>) -> Restarted {
    restarted_on(dir, cards, true, false).await
}

async fn restarted_on(
    dir: &Path,
    cards: Vec<zuse_protocol::UserInputQuestion>,
    cloud: bool,
    joins: bool,
) -> Restarted {
    let requests: Arc<Mutex<Vec<RunRequest>>> = Default::default();
    let count = cards.len();
    let core = asking_core_with(dir, requests.clone(), cards.clone(), cloud, joins);
    zuse_rpc::memory_client(core.rpc_service())
        .call(
            zuse_rpc::methods::MUTATE,
            serde_json::json!({
                "op": "createChat",
                "chatId": CHAT,
                "deviceId": core.device_id,
                "cwd": dir,
                "config": {"harness": "mock", "model": "fixture", "sandbox": "workspace-write"},
            }),
        )
        .await
        .expect("createChat");
    core.workspace.rename_chat(CHAT, "Pre-titled").unwrap();
    let rig = Rig {
        core,
        prompts: Default::default(),
        finish: tokio::sync::broadcast::channel(1).0,
    };
    let runtime = &rig.core.chat_runtime;
    let ended = Arc::new(Mutex::new(Vec::new()));
    let observed = ended.clone();
    // ZAP-52: a computer may shut down right after it reports the question,
    // and keeps it only if the chat waits by then.
    let sessions = Arc::new(Mutex::new(Some(rig.core.sessions.clone())));
    let asked = sessions.clone();
    let too_early = Arc::new(Mutex::new(Vec::new()));
    let early = too_early.clone();
    runtime
        .set_execution_observer(Arc::new(move |fact| {
            if fact.state == State::WaitingInput
                && let Some(sessions) = &*asked.lock().unwrap()
            {
                let status = sessions.session_status(CHAT).map(|chat| chat.status);
                if status != Some(zuse_protocol::SessionStatus::AwaitingInput) {
                    early.lock().unwrap().push(status);
                }
            }
            observed.lock().unwrap().push(fact.state);
            Ok(())
        }))
        .unwrap();
    runtime
        .admit(
            CHAT,
            mailbox("ask", run("ask-message", "plan the work"), None),
            None,
        )
        .await
        .unwrap();
    runtime.drain(CHAT).await.unwrap();
    if joins {
        wait_for(|| runtime.turn_in_flight(CHAT), "the turn to start").await;
        let steer = SessionCommandPayload::Steer {
            prompt: "and this".into(),
            message_id: Some("joined-message".into()),
        };
        runtime
            .admit(CHAT, mailbox("join", steer, Some("ask-message")), None)
            .await
            .unwrap();
    }
    // Each card is reported for each message of the turn.
    let count_reports = count * if joins { 2 } else { 1 };
    wait_for(
        || {
            ended
                .lock()
                .unwrap()
                .iter()
                .filter(|state| **state == State::WaitingInput)
                .count()
                == count_reports
        },
        "every card",
    )
    .await;
    sessions.lock().unwrap().take();
    let too_early = std::mem::take(&mut *too_early.lock().unwrap());
    assert!(too_early.is_empty(), "reported while {too_early:?}");
    wait_for(
        || input_cards(&rig.entries(), true).len() == count,
        "the cards on screen",
    )
    .await;
    ended.lock().unwrap().clear();
    rig.core.shutdown().await;
    let ended = ended.lock().unwrap().clone();
    drop(rig);

    let core = asking_core_with(dir, requests.clone(), cards, cloud, joins);
    let facts = Arc::new(Mutex::new(Vec::new()));
    let observed = facts.clone();
    core.chat_runtime
        .set_execution_observer(Arc::new(move |fact| {
            observed.lock().unwrap().push(fact.clone());
            Ok(())
        }))
        .unwrap();
    let rig = Rig {
        core,
        prompts: Default::default(),
        finish: tokio::sync::broadcast::channel(1).0,
    };
    let cards = input_cards(&rig.entries(), false);
    Restarted {
        rig,
        requests,
        ended,
        facts,
        cards,
    }
}

impl Restarted {
    async fn send(&self, command: SessionCommandEntry) -> SessionCommandStatus {
        let id = command.id.clone();
        let runtime = &self.rig.core.chat_runtime;
        runtime.admit(CHAT, command, None).await.unwrap();
        runtime.drain(CHAT).await.unwrap();
        wait_for(
            || {
                self.rig
                    .command(&id)
                    .is_some_and(|c| c.status != SessionCommandStatus::Pending)
            },
            "the command's outcome",
        )
        .await;
        self.rig.command(&id).unwrap().status
    }
    fn states(&self, message: &str) -> Vec<State> {
        self.facts
            .lock()
            .unwrap()
            .iter()
            .filter(|fact| fact.message_id == message)
            .map(|fact| fact.state)
            .collect()
    }
    /// The question is over: its turn cancelled once, no card, no carry, and
    /// a late answer starts nothing. The next message runs.
    async fn assert_ended_and_free(&self) {
        let runtime = &self.rig.core.chat_runtime;
        assert_eq!(self.states("ask-message"), [State::Cancelled]);
        assert_eq!(input_cards(&self.rig.entries(), true), [""; 0]);
        assert_eq!(runtime.carried_question_message(CHAT), None);
        assert_eq!(
            self.send(answer("late", &self.cards[0])).await,
            SessionCommandStatus::Rejected
        );
        assert_eq!(self.requests.lock().unwrap().len(), 1, "nothing ran");
        assert_eq!(
            self.send(mailbox("next", run("next-message", "go on"), None))
                .await,
            SessionCommandStatus::Applied
        );
        wait_for(
            || self.states("next-message").last() == Some(&State::Completed),
            "the next message's turn",
        )
        .await;
        assert_eq!(self.requests.lock().unwrap().len(), 2);
    }
}

/// INVARIANT ZAP-52 (review of 2026-12-23): the user presses Stop on a
/// question whose computer was shut down in between. No agent runs, yet the
/// turn ends as cancelled, or the server would show it waiting and hold every
/// later message.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_ends_a_question_kept_across_a_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let asked = restarted_with(dir.path(), vec![question("q1", "Where?")]).await;
    assert_eq!(asked.ended, [], "the question is kept");
    // A Stop bound to another message leaves the question alone.
    for (stop, command, message) in [
        ("stop-other", "other", "other-message"),
        ("stop", "ask", "ask-message"),
    ] {
        assert_eq!(asked.states("ask-message"), []);
        asked
            .rig
            .core
            .chat_runtime
            .bind_interrupt(CHAT, stop, Some((command, message)))
            .unwrap();
        assert_eq!(
            asked
                .send(mailbox(stop, SessionCommandPayload::Interrupt {}, None))
                .await,
            SessionCommandStatus::Applied
        );
    }
    asked.assert_ended_and_free().await;
    asked.rig.core.shutdown().await;
}

/// The same Stop on a device, where it names no message.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_on_a_device_ends_a_question_kept_across_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let asked = restarted_on(dir.path(), vec![question("q1", "Where?")], false, false).await;
    assert_eq!(asked.ended, []);
    assert_eq!(
        asked
            .send(mailbox("stop", SessionCommandPayload::Interrupt {}, None))
            .await,
        SessionCommandStatus::Applied
    );
    asked.assert_ended_and_free().await;
    asked.rig.core.shutdown().await;
}

/// INVARIANT ZAP-52: a dismissed card (an answer with nothing in it) ends the
/// kept question's turn; it does not speak for the user in a new one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dismiss_ends_a_question_kept_across_a_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let asked = restarted_with(dir.path(), vec![question("q1", "Where?")]).await;
    let dismiss = SessionCommandPayload::RespondInput {
        request_id: asked.cards[0].clone(),
        answers: Vec::new(),
    };
    assert_eq!(
        asked.send(mailbox("dismiss", dismiss, None)).await,
        SessionCommandStatus::Applied
    );
    asked.assert_ended_and_free().await;
    asked.rig.core.shutdown().await;
}

/// INVARIANT ZAP-52 (review of 2026-12-23): a new turn in the chat ends a
/// kept question the same way Stop does. Forgetting it without a word left
/// its card open with nothing to answer, and its turn waiting on the server,
/// which held every later message.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_turn_ends_a_question_kept_across_a_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let asked = restarted_with(dir.path(), vec![question("q1", "Where?")]).await;
    assert_eq!(asked.ended, [], "the question is kept");
    assert_eq!(
        asked
            .send(mailbox("next", run("next-message", "go on"), None))
            .await,
        SessionCommandStatus::Applied
    );
    wait_for(
        || asked.states("next-message").last() == Some(&State::Completed),
        "the next message's turn",
    )
    .await;
    let runtime = &asked.rig.core.chat_runtime;
    assert_eq!(asked.states("ask-message"), [State::Cancelled]);
    assert_eq!(input_cards(&asked.rig.entries(), true), [""; 0]);
    assert_eq!(runtime.carried_question_message(CHAT), None);
    assert_eq!(
        asked.send(answer("late", &asked.cards[0])).await,
        SessionCommandStatus::Rejected
    );
    assert_eq!(asked.requests.lock().unwrap().len(), 2, "one new turn");
    asked.rig.core.shutdown().await;
}

/// An answer that says nothing, as released apps send for a clicked option.
/// A question kept on purpose stays open for a real one. A question that
/// ended with its computer says why the answer was not used.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_empty_answer_keeps_a_kept_question_and_is_told_to_a_lost_one() {
    let dir = tempfile::tempdir().unwrap();
    let asked = restarted_with(dir.path(), vec![question("q1", "Where?")]).await;
    let runtime = &asked.rig.core.chat_runtime;
    let empty = |id: &str, request_id: &str| {
        let answers = vec![zuse_protocol::UserInputAnswer {
            question_id: "q1".into(),
            labels: vec!["".into()],
            attachments: Vec::new(),
        }];
        let request_id = request_id.to_owned();
        mailbox(
            id,
            SessionCommandPayload::RespondInput {
                request_id,
                answers,
            },
            None,
        )
    };
    let told = || {
        let entries = asked.rig.entries();
        let mut parts = entries.iter().flat_map(|entry| &entry.parts);
        parts.any(|part| {
            matches!(part, zuse_model::MessagePart::Error { message, .. }
                if message.starts_with("Your answer was not used"))
        })
    };
    let kept = asked.cards[0].clone();
    assert_eq!(
        asked.send(empty("empty", &kept)).await,
        SessionCommandStatus::Rejected
    );
    assert_eq!(input_cards(&asked.rig.entries(), true), [kept.as_str()]);
    assert!(!told());

    runtime
        .reopen(CHAT)
        .unwrap()
        .doc()
        .push_message(&SessionMessageEntry {
            parts: vec![zuse_model::MessagePart::Input {
                id: "lost-card".into(),
                request_id: "lost-card".into(),
                questions: vec![question("q1", "Which?")],
                resolved: true,
                answers: Vec::new(),
            }],
            id: "lost-turn".into(),
            role: MessageRole::Assistant,
            created_at: 1,
            device_id: asked.rig.core.device_id.clone(),
            status: Some(zuse_doc::MessageStatus::Aborted),
            continuation_of: None,
            duration_ms: None,
        })
        .unwrap();
    assert_eq!(
        asked.send(empty("late", "lost-card")).await,
        SessionCommandStatus::Rejected
    );
    assert!(told(), "why the answer was not used");
    assert_eq!(input_cards(&asked.rig.entries(), true), [kept.as_str()]);
    assert!(runtime.carried_question_message(CHAT).is_some());
    assert_eq!(asked.requests.lock().unwrap().len(), 1, "nothing ran");
    asked.rig.core.shutdown().await;
}

/// INVARIANT ZAP-52 (review of 2026-12-23): dismissing a card ends the kept
/// question only when that card is the kept question's. A card an earlier
/// turn left open is not, and dismissing it leaves the kept turn waiting.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dismiss_of_another_card_leaves_a_kept_question_alone() {
    let dir = tempfile::tempdir().unwrap();
    let asked = restarted_with(dir.path(), vec![question("q1", "Where?")]).await;
    let runtime = &asked.rig.core.chat_runtime;
    runtime
        .reopen(CHAT)
        .unwrap()
        .doc()
        .push_message(&SessionMessageEntry {
            parts: vec![zuse_model::MessagePart::Input {
                id: "older-card".into(),
                request_id: "older-card".into(),
                questions: vec![question("q0", "Which?")],
                resolved: false,
                answers: Vec::new(),
            }],
            id: "older-turn".into(),
            role: MessageRole::Assistant,
            created_at: 1,
            device_id: asked.rig.core.device_id.clone(),
            status: Some(zuse_doc::MessageStatus::Aborted),
            continuation_of: None,
            duration_ms: None,
        })
        .unwrap();
    let dismiss = |request_id: &str| SessionCommandPayload::RespondInput {
        request_id: request_id.into(),
        answers: Vec::new(),
    };
    assert_eq!(
        asked
            .send(mailbox("dismiss-older", dismiss("older-card"), None))
            .await,
        SessionCommandStatus::Rejected
    );
    assert_eq!(asked.states("ask-message"), [], "the kept turn still waits");
    assert_eq!(
        runtime.carried_question_message(CHAT).as_deref(),
        Some("ask-message")
    );
    assert!(input_cards(&asked.rig.entries(), true).contains(&asked.cards[0]));
    assert_eq!(
        asked
            .send(mailbox("dismiss", dismiss(&asked.cards[0]), None))
            .await,
        SessionCommandStatus::Applied
    );
    assert_eq!(asked.states("ask-message"), [State::Cancelled]);
    assert_eq!(runtime.carried_question_message(CHAT), None);
    asked.rig.core.shutdown().await;
}

/// INVARIANT ZAP-52: a pending request whose answer only the live process can
/// take is never kept, whichever request came last: an approval would resume
/// as prompt text, and a private secret's card lost its broker. The turn ends
/// with the shutdown. Nobody stopped it, so it is lost with its computer
/// (SILENT-19) and the person can retry it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_shutdown_ends_a_turn_waiting_on_more_than_questions() {
    let mut approval = question("approve", "Run it?");
    approval.approval = Some(zuse_protocol::permission::ToolApproval::new(
        "Bash",
        serde_json::json!({"command": "deploy"}),
        "here",
        "there",
    ));
    let secret = question("private-secret:token", "Paste the token");
    let lost = State::OutcomeUnknown(zuse_engine::execution_progress::FailureClass::RuntimeLost);
    let mut kept = Vec::new();
    for cards in [
        vec![approval, question("q1", "Where?")],
        vec![secret.clone()],
        vec![secret, question("q1", "Where?")],
    ] {
        let dir = tempfile::tempdir().unwrap();
        let ids: Vec<_> = cards.iter().map(|card| card.id.clone()).collect();
        let asked = restarted_with(dir.path(), cards).await;
        let runtime = &asked.rig.core.chat_runtime;
        if asked.ended != [lost]
            || !input_cards(&asked.rig.entries(), true).is_empty()
            || runtime.carried_question_message(CHAT).is_some()
        {
            kept.push(ids);
        }
        asked.rig.core.shutdown().await;
    }
    assert!(kept.is_empty(), "kept: {kept:?}");
}

/// INVARIANT ZAP-52: several questions kept together each take their answer,
/// and the turn resumes once, with all of them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn questions_kept_together_resume_the_turn_with_every_answer() {
    let dir = tempfile::tempdir().unwrap();
    let asked = restarted_with(
        dir.path(),
        vec![question("q1", "Where?"), question("q1", "When?")],
    )
    .await;
    assert_eq!(asked.ended, []);
    assert_eq!(
        asked.send(answer("first", &asked.cards[0])).await,
        SessionCommandStatus::Applied
    );
    assert_eq!(asked.requests.lock().unwrap().len(), 1, "one still waits");
    assert_eq!(
        input_cards(&asked.rig.entries(), true),
        asked.cards[1..],
        "the other card stays"
    );
    assert_eq!(asked.states("ask-message"), []);
    assert_eq!(
        asked.send(answer("second", &asked.cards[1])).await,
        SessionCommandStatus::Applied
    );
    wait_for(
        || asked.states("ask-message").last() == Some(&State::Completed),
        "the resumed turn",
    )
    .await;
    let requests = asked.requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 2);
    for line in ["Where? — here", "When? — here"] {
        assert!(requests[1].prompt.contains(line), "{}", requests[1].prompt);
    }
    asked.rig.core.shutdown().await;
}

/// MSG-30: a question asked after another message joined the turn is kept for
/// both of them. Its answer goes on with one turn, which ends both; a Stop
/// that names either one ends both.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_of_a_joined_turn_is_kept_for_each_of_its_messages() {
    let cards = || vec![question("q1", "Where?")];
    for stopped in [None, Some(("ask", "ask-message"))] {
        let dir = tempfile::tempdir().unwrap();
        let asked = restarted_on(dir.path(), cards(), true, true).await;
        let runtime = &asked.rig.core.chat_runtime;
        assert_eq!(asked.ended, [], "neither message is over");
        for message in ["ask-message", "joined-message"] {
            assert!(runtime.carries_question_of(CHAT, message), "{message}");
        }
        let (outcome, command) = match stopped {
            None => (State::Completed, answer("answer", &asked.cards[0])),
            Some(target) => {
                runtime.bind_interrupt(CHAT, "stop", Some(target)).unwrap();
                let stop = mailbox("stop", SessionCommandPayload::Interrupt {}, None);
                (State::Cancelled, stop)
            }
        };
        assert_eq!(asked.send(command).await, SessionCommandStatus::Applied);
        for message in ["ask-message", "joined-message"] {
            wait_for(
                || asked.states(message).last() == Some(&outcome),
                "each message to end with the turn",
            )
            .await;
        }
        asked.rig.core.shutdown().await;
    }
}

/// Asks for `card` when told to, waits for its answer, and only then reads the
/// message it was sent: an agent that reads its mail between two steps.
struct CardHarness {
    card: zuse_protocol::UserInputQuestion,
    ask: Arc<tokio::sync::Notify>,
    /// Not before a message is in its mailbox. The transcript has a message
    /// a moment earlier.
    after_message: bool,
    /// The answer, then the message.
    heard: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl Harness for CardHarness {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Card"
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
        mut controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let (card, ask, heard) = (self.card.clone(), self.ask.clone(), self.heard.clone());
        let after_message = self.after_message;
        let (tx, rx) = tokio::sync::mpsc::channel::<Result<AgentEvent, HarnessError>>(16);
        tokio::spawn(async move {
            let _ = tx
                .send(Ok(AgentEvent::SessionStarted {
                    harness: HarnessId::Mock,
                    model: "mock-1".into(),
                    tools: vec![],
                    cwd: request.cwd.clone(),
                    session_id: "card-session".into(),
                    assistant_message_id: uuid::Uuid::new_v4().to_string(),
                }))
                .await;
            ask.notified().await;
            while after_message && controls.steering.is_empty() {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            let answers = (controls.request_input)(vec![card]).await;
            let label = |answer: zuse_protocol::UserInputAnswer| answer.labels.join(", ");
            let answer = answers.unwrap_or_default().pop().map(label);
            heard
                .lock()
                .unwrap()
                .push(answer.unwrap_or_else(|| "dismissed".into()));
            let Some(message) = controls.steering.recv().await else {
                return;
            };
            let _ = tx
                .send(Ok(AgentEvent::Steered {
                    assistant_message_id: None,
                    next_assistant_message_id: Some(uuid::Uuid::new_v4().to_string()),
                    message_id: None,
                }))
                .await;
            heard.lock().unwrap().push(message.prompt);
            let _ = tx
                .send(Ok(AgentEvent::TextDelta {
                    text: "heard it".into(),
                }))
                .await;
            let _ = tx
                .send(Ok(AgentEvent::Done {
                    status: DoneStatus::Completed,
                    result: None,
                    error: None,
                    session_id: Some("card-session".into()),
                }))
                .await;
        });
        Ok(futures::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|event| (event, rx))
        })
        .boxed())
    }
}

struct CardRig {
    core: EngineCore,
    ask: Arc<tokio::sync::Notify>,
    heard: Arc<Mutex<Vec<String>>>,
}

impl CardRig {
    /// A turn that runs and has not asked yet.
    async fn start(
        path: &Path,
        card: zuse_protocol::UserInputQuestion,
        after_message: bool,
    ) -> Self {
        let ask = Arc::new(tokio::sync::Notify::new());
        let heard = Arc::new(Mutex::new(Vec::new()));
        let agent = CardHarness {
            card,
            ask: ask.clone(),
            after_message,
            heard: heard.clone(),
        };
        let core = core_with(path, false, agent).await;
        let first = mailbox("run-1", run(FIRST, "start"), None);
        core.chat_runtime.admit(CHAT, first, None).await.unwrap();
        wait_for(|| core.chat_runtime.turn_in_flight(CHAT), "the turn").await;
        Self { core, ask, heard }
    }
    fn heard(&self) -> Vec<String> {
        self.heard.lock().unwrap().clone()
    }
    fn entries(&self) -> Vec<SessionMessageEntry> {
        let handle = self.core.chat_runtime.reopen(CHAT).unwrap();
        handle.doc().read_entries().unwrap()
    }
    async fn send(&self, message: &str, prompt: &str) {
        let steer = SessionCommandPayload::Steer {
            prompt: prompt.into(),
            message_id: Some(message.into()),
        };
        let steer = mailbox("steer-1", steer, Some(FIRST));
        let runtime = &self.core.chat_runtime;
        runtime.admit(CHAT, steer, None).await.unwrap();
        let sent = || self.entries().iter().any(|entry| entry.id == message);
        wait_for(sent, "the message in the transcript").await;
    }
    async fn card(&self) -> String {
        self.ask.notify_one();
        wait_for(|| open_question(&self.entries()).is_some(), "the card").await;
        open_question(&self.entries()).unwrap()
    }
    /// The message was read without an answer, and no card is left.
    async fn read_the_message(self, prompt: &str) {
        wait_for(|| self.heard().len() == 2, "the message to be read").await;
        let unanswered = zuse_protocol::UserInputAnswer::UNANSWERED;
        assert_eq!(self.heard(), [unanswered, prompt]);
        let runtime = &self.core.chat_runtime;
        wait_for(|| !runtime.turn_in_flight(CHAT), "the turn to end").await;
        assert_eq!(open_question(&self.entries()), None);
        self.core.shutdown().await;
    }
}

/// INVARIANT ZAP-86 (2026-12-26, a new Intern's opening question): a person
/// writes while a question is open. The card closes and the agent reads the
/// message; before, both waited until somebody answered.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_message_closes_an_open_question() {
    let dir = tempfile::tempdir().unwrap();
    let rig = CardRig::start(dir.path(), question("q1", "Where?"), false).await;
    rig.card().await;
    rig.send(SECOND, "something else").await;
    rig.read_the_message("something else").await;
}

/// INVARIANT ZAP-86, as it happened: the message got into the turn first, and
/// then the agent asked. No card opens.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_asked_before_a_persons_message_was_read_opens_no_card() {
    let dir = tempfile::tempdir().unwrap();
    let rig = CardRig::start(dir.path(), question("q1", "Where?"), true).await;
    rig.send(SECOND, "something else").await;
    rig.ask.notify_one();
    wait_for(|| rig.heard().len() == 2, "the message to be read").await;
    let asked = |entry: &SessionMessageEntry| {
        let mut parts = entry.parts.iter();
        parts.any(|part| matches!(part, zuse_model::MessagePart::Input { .. }))
    };
    assert!(!rig.entries().iter().any(asked), "{:?}", rig.entries());
    rig.read_the_message("something else").await;
}

/// INVARIANT ZAP-86: nobody but a person closes a question, and nobody's
/// message answers a permission. Both wait, whichever came first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_report_or_a_permission_waits_for_the_answer() {
    let mut permission = question("q1", "Allow this?");
    permission.approval = Some(zuse_protocol::permission::ToolApproval::new(
        "mock:tool",
        serde_json::json!({"command": "ls"}),
        "here",
        "there",
    ));
    let report = ("zapper-report-1", "Status: completed");
    for (card, (message, prompt), asks_first) in [
        (question("q1", "Where?"), report, true),
        (question("q1", "Where?"), report, false),
        (permission.clone(), (SECOND, "something else"), true),
        (permission, (SECOND, "something else"), false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let rig = CardRig::start(dir.path(), card, !asks_first).await;
        let request = if asks_first {
            let request = rig.card().await;
            rig.send(message, prompt).await;
            request
        } else {
            rig.send(message, prompt).await;
            rig.card().await
        };
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(rig.heard().is_empty(), "{message}: {:?}", rig.heard());
        assert_eq!(open_question(&rig.entries()).as_ref(), Some(&request));
        let answers = vec![zuse_protocol::UserInputAnswer {
            question_id: "q1".into(),
            labels: vec!["here".into()],
            attachments: Vec::new(),
        }];
        let sessions = &rig.core.sessions;
        assert!(sessions.respond_input(CHAT, &request, answers).unwrap());
        wait_for(|| rig.heard().len() == 2, "the answer and the message").await;
        assert_eq!(rig.heard(), ["here", prompt]);
        rig.core.shutdown().await;
    }
}
