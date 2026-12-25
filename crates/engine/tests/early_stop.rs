//! A Stop pressed right after a message was sent stops its turn, wherever the
//! message is by then: on its way to the agent, between the last look for a
//! Stop and the run being there to stop, with an agent that is starting, or
//! handed to one still running from the last turn that hasn't taken it up.
//! It never hits another turn or a later attempt. A computer going to sleep
//! ends its turns the same way, but nobody stopped them.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;

use zuse_doc::{SessionCommandEntry, SessionCommandPayload, SessionCommandStatus};
use zuse_engine::execution_progress::{FailureClass, State};
use zuse_engine::{EngineCore, EngineProfile, HarnessRegistry, SteerOutcome};
use zuse_protocol::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SteeringMode, ToolCall,
};
use zuse_providers::{Harness, HarnessError, RunControls};

const CHAT: &str = "early-stop";

/// An agent whose turn completes at once. The engine asks it for its idle
/// window as the last thing before it registers a run, and whether it takes
/// the prompt right before it hands one to a running agent, so the test can
/// hold a message there.
struct Agent {
    prompts: Arc<Mutex<Vec<String>>>,
    hold: Mutex<Option<Hold>>,
    hold_handover: Mutex<Option<Hold>>,
    /// Times a running agent was told to stop.
    told: Arc<AtomicUsize>,
}
/// Prompts that make the agent behave badly.
const NEVER_STARTS: &str = "never start";
/// Takes the prompt and says nothing until it is stopped.
const SILENT: &str = "say nothing";
/// Completes its turn and stays running for the next message.
const STAYS: &str = "stay";
const TALKS_ON: &str = "talk on after a Stop";
/// Ends its program when only its turn is to end.
const GIVES_UP: &str = "give up when the turn is stopped";
struct Hold {
    reached: mpsc::Sender<()>,
    go_on: mpsc::Receiver<()>,
}

fn completed() -> AgentEvent {
    AgentEvent::Done {
        status: DoneStatus::Completed,
        result: None,
        error: None,
        session_id: Some("agent-session".into()),
    }
}
fn interrupted() -> AgentEvent {
    AgentEvent::Done {
        status: DoneStatus::Interrupted,
        result: None,
        error: None,
        session_id: None,
    }
}
fn text(text: &str) -> AgentEvent {
    AgentEvent::TextDelta { text: text.into() }
}
/// Hold whoever comes by until the test lets it go on.
fn hold(at: &Mutex<Option<Hold>>) {
    let held = at.lock().unwrap().take();
    if let Some(held) = held {
        held.reached.send(()).unwrap();
        held.go_on.recv().unwrap();
    }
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
    fn stops_turn_in_place(&self) -> bool {
        true
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[]
    }
    fn parked_idle_window(&self) -> Option<Duration> {
        hold(&self.hold);
        None
    }
    fn validate_prompt(&self, _prompt: &str) -> Result<(), HarnessError> {
        hold(&self.hold_handover);
        Ok(())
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
        let (events, stream) = tokio::sync::mpsc::unbounded_channel();
        let say = move |event| drop(events.send(Ok(event)));
        let stop = controls.interrupt.clone();
        let turn = controls.turn.clone();
        let mut steering = controls.steering;
        let (prompts, told) = (self.prompts.clone(), self.told.clone());
        say(AgentEvent::SessionStarted {
            harness: HarnessId::Mock,
            model: "fixture".into(),
            tools: vec![],
            cwd: request.cwd,
            session_id: "agent-session".into(),
            assistant_message_id: uuid::Uuid::new_v4().to_string(),
        });
        tokio::spawn(async move {
            match request.prompt.as_str() {
                SILENT | GIVES_UP => {}
                TALKS_ON => say(text("the start")),
                STAYS => {
                    say(text("the whole answer"));
                    say(completed());
                }
                _ => {
                    say(text("the whole answer"));
                    return say(completed());
                }
            }
            loop {
                let message = tokio::select! {
                    biased;
                    _ = stop.cancelled() => break,
                    _ = turn.stop_requested() => {
                        if request.prompt == GIVES_UP {
                            return;
                        }
                        say(interrupted());
                        continue;
                    }
                    Some(message) = steering.recv() => message,
                };
                // As every agent's driver does.
                let id = message.message_id.as_deref().unwrap();
                if turn.steer_cancelled(id) {
                    turn.forget_steer(id);
                    continue;
                }
                prompts.lock().unwrap().push(message.prompt.clone());
                if !message.prompt.contains(SILENT) {
                    say(AgentEvent::Steered {
                        assistant_message_id: None,
                        next_assistant_message_id: None,
                        message_id: message.message_id,
                    });
                    say(text("another answer"));
                    say(completed());
                }
            }
            told.fetch_add(1, Ordering::SeqCst);
            if request.prompt == TALKS_ON {
                say(text("the rest"));
                say(AgentEvent::ToolCall {
                    id: "late".into(),
                    call: ToolCall::Exec {
                        command: "touch a-file".into(),
                    },
                });
            }
            say(interrupted());
        });
        Ok(futures::stream::unfold(stream, |mut stream| async move {
            stream.recv().await.map(|event| (event, stream))
        })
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
        hold_handover: Mutex::default(),
        told: Arc::default(),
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
    /// Every message ended, and was reported over exactly once.
    async fn over(self) {
        self.core.shutdown().await;
        let facts = self.facts.lock().unwrap();
        // A Stop reports its own end, for no message.
        let messages = facts.iter().map(|(message, _)| message);
        let messages: BTreeSet<_> = messages.filter(|id| !id.is_empty()).collect();
        for message in messages {
            let ends = facts.iter().filter(|(id, state)| {
                id == message && !matches!(state, State::Running | State::WaitingInput)
            });
            assert_eq!(ends.count(), 1, "{message}: {facts:?}");
        }
    }
    fn told(&self) -> usize {
        self.agent.told.load(Ordering::SeqCst)
    }
    /// Send a message and let the engine work on it.
    async fn send(&self, message: &str, prompt: &str) {
        self.admit(&format!("run-{message}"), message, prompt).await;
        self.core.chat_runtime.drain(CHAT).await.unwrap();
    }
    /// The last turn is over and its agent still runs.
    async fn with_a_warm_agent() -> Self {
        let rig = rig(None).await;
        rig.core.chat_runtime.require_canonical_commands();
        rig.send("message-1", STAYS).await;
        assert_eq!(rig.ended("message-1").await, State::Completed);
        rig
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
        let stop = self
            .core
            .sessions
            .stop_admitted_message(CHAT, message, None);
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
        .stop_admitted_message(CHAT, "message-1", None)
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
    // Its agent never heard of the conversation, so it is told what was said.
    let prompts = rig.prompts();
    assert_eq!(prompts.len(), 1, "{prompts:?}");
    assert!(prompts[0].contains("next"), "{prompts:?}");
    rig.over().await;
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
    rig.over().await;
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
            .stop_admitted_message(CHAT, "message-1", None)
            .await
            .unwrap();
    }
    rig.admit("message-1:2", "message-1", "again").await;
    runtime.drain(CHAT).await.unwrap();
    assert_eq!(rig.ended("message-1").await, State::Completed);
    assert_eq!(rig.prompts(), ["again"]);
    rig.over().await;
}

/// The Stop ends the turn and drops the follow-up its agent hasn't read. That
/// ends this attempt: the follow-up sent again runs like a new message.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_follow_up_a_stop_dropped_runs_when_it_is_sent_again() {
    let rig = rig(None).await;
    let runtime = &rig.core.chat_runtime;
    runtime.require_canonical_commands();
    rig.send("message-1", SILENT).await;
    rig.unread("message-2").await;
    runtime
        .bind_interrupt(CHAT, "stop", Some(("run-message-1", "message-1")))
        .unwrap();
    let stop = rig
        .core
        .sessions
        .stop_admitted_message(CHAT, "message-1", None);
    stop.await.unwrap();
    assert_eq!(rig.ended("message-1").await, State::Cancelled);
    assert_eq!(rig.ended("message-2").await, State::Cancelled);
    rig.facts.lock().unwrap().clear();

    rig.admit("message-2:2", "message-2", "again").await;
    runtime.drain(CHAT).await.unwrap();
    assert_eq!(rig.ended("message-2").await, State::Completed);
    let prompts = rig.prompts();
    assert!(prompts.last().unwrap().contains("again"), "{prompts:?}");
    rig.over().await;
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
    rig.over().await;
}

/// An agent that took the message and hasn't said a word yet.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_ends_a_turn_whose_agent_has_said_nothing_yet() {
    let rig = rig(None).await;
    rig.send("message-1", SILENT).await;
    rig.stop_once("message-1", |rig| !rig.prompts().is_empty())
        .await;
    assert_eq!(rig.ended("message-1").await, State::Cancelled);
    assert_eq!(rig.told(), 1);
    rig.over().await;
}

/// The usual case in a conversation: the agent of the last turn still runs
/// and gets the message, but hasn't taken it up. A Stop that found nothing to
/// stop here said it was done, and the whole answer ran.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_ends_a_message_a_running_agent_has_not_taken_up() {
    let rig = Rig::with_a_warm_agent().await;
    rig.send("message-2", SILENT).await;
    rig.stop_once("message-2", |rig| rig.prompts().len() == 2)
        .await;
    assert_eq!(rig.ended("message-2").await, State::Cancelled);
    assert_eq!(rig.told(), 1, "the agent was told to stop");

    rig.send("message-3", "next").await;
    assert_eq!(rig.ended("message-3").await, State::Completed);
    assert_eq!(rig.prompts(), [STAYS, SILENT, "next"]);
    rig.over().await;
}

/// The same for a message that runs again after its first attempt was cut
/// off: its agent reads more than the person wrote.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_ends_a_rerun_a_running_agent_has_not_taken_up() {
    let rig = Rig::with_a_warm_agent().await;
    let again = zuse_protocol::cloud_task_commands::mark_cut_off(SILENT);
    rig.send("message-2", &again).await;
    rig.stop_once("message-2", |rig| rig.prompts().len() == 2)
        .await;
    assert_eq!(rig.ended("message-2").await, State::Cancelled);
    assert_eq!(rig.told(), 1, "the agent was told to stop");
    let prompt = &rig.prompts()[1];
    assert!(
        prompt.contains("interrupted before it finished"),
        "{prompt}"
    );
    // The person reads their own words, never what only the agent is told.
    let shown = rig.transcript();
    assert!(shown.contains(&format!("{SILENT:?}")), "{shown}");
    assert!(!shown.contains("interrupted before it finished"), "{shown}");
    assert!(!shown.contains("An earlier attempt"), "{shown}");
    rig.over().await;
}

/// The Stop looks for the message while it is being handed to the running
/// agent: it is not on its way any more, and not with the agent yet.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_while_a_running_agent_is_given_the_message_ends_it() {
    let rig = Rig::with_a_warm_agent().await;
    let (reached, held) = mpsc::channel();
    let (release, go_on) = mpsc::channel();
    *rig.agent.hold_handover.lock().unwrap() = Some(Hold { reached, go_on });
    rig.admit("run-2", "message-2", SILENT).await;
    let core = rig.core.clone();
    let drained = tokio::spawn(async move { core.chat_runtime.drain(CHAT).await });
    tokio::task::spawn_blocking(move || held.recv_timeout(Duration::from_secs(10)).unwrap())
        .await
        .unwrap();
    let stop = rig
        .core
        .sessions
        .stop_admitted_message(CHAT, "message-2", None);
    stop.await.unwrap();
    release.send(()).unwrap();
    assert_eq!(rig.ended("message-2").await, State::Cancelled);
    drained.await.unwrap().unwrap();
    assert_eq!(rig.told(), 1);
    rig.over().await;
}

/// A computer that shuts down or updates is no Stop: the message it gave to
/// the agent, unread, is not reported as one a person stopped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_shutdown_never_calls_an_unread_message_stopped() {
    let rig = Rig::with_a_warm_agent().await;
    rig.send("message-2", SILENT).await;
    while rig.prompts().len() < 2 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    rig.core.shutdown().await;
    assert_eq!(rig.told(), 1);
    let facts = rig.facts.lock().unwrap();
    assert!(!facts.iter().any(|(id, _)| id == "message-2"), "{facts:?}");
}

/// A Stop of a turn that is over leaves the next message alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_stop_never_hits_the_next_message() {
    let rig = Rig::with_a_warm_agent().await;
    rig.send("message-2", SILENT).await;
    let sessions = &rig.core.sessions;
    for _ in 0..2 {
        let stopped = sessions
            .stop_admitted_message(CHAT, "message-1", None)
            .await;
        assert!(!stopped.unwrap());
    }
    assert_eq!(rig.told(), 0);
    rig.stop_once("message-2", |rig| rig.prompts().len() == 2)
        .await;
    assert_eq!(rig.ended("message-2").await, State::Cancelled);
    rig.over().await;
}

/// What an agent still says once it has been told to stop is not shown. What
/// it still does is: a Stop never hides an agent at work.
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
    assert_eq!(rig.told(), 1);
    assert!(shown.contains("touch a-file"), "{shown}");
    rig.over().await;
}

/// How a message ends that a computer going to sleep took with it unread:
/// lost with its computer, which the server sends again. Never "stopped", and
/// never without a word.
const LOST: State = State::OutcomeUnknown(FailureClass::RuntimeLost);

impl Rig {
    /// `message` is given to the agent, which doesn't take it up.
    async fn unread(&self, message: &str) {
        let had = self.prompts().len();
        let sessions = &self.core.sessions;
        let given = sessions.steer(CHAT, SILENT, Some(message.into())).await;
        assert_eq!(given.unwrap(), SteerOutcome::Accepted);
        tokio::time::timeout(Duration::from_secs(10), async {
            while self.prompts().len() == had {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the agent has it");
    }
}

/// Sleep can come while a turn works: a person asks for it, or the credits
/// run out. The follow-up the agent hasn't read is reported before the
/// computer sleeps, and runs in the same agent once it is sent again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_unread_when_the_computer_sleeps_is_reported_and_runs_later() {
    let rig = rig(None).await;
    let runtime = &rig.core.chat_runtime;
    runtime.require_canonical_commands();
    rig.send("message-1", TALKS_ON).await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while !rig.transcript().contains("the start") {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the turn works");
    rig.unread("message-2").await;
    let parked = runtime.park().await.unwrap();
    // What isn't reported by now is not heard of until the computer wakes.
    let facts = std::mem::take(&mut *rig.facts.lock().unwrap());
    let of = |message: &str| {
        let of = facts.iter().filter(|(id, _)| id == message);
        of.map(|(_, state)| *state).collect::<Vec<_>>()
    };
    assert_eq!(of("message-1"), [State::Running, State::Cancelled]);
    assert_eq!(of("message-2"), [LOST]);

    runtime.resume(parked).unwrap();
    rig.admit("message-2:2", "message-2", "again").await;
    runtime.drain(CHAT).await.unwrap();
    assert_eq!(rig.ended("message-2").await, State::Completed);
    assert_eq!(rig.prompts(), [TALKS_ON, SILENT, "again"]);
    rig.over().await;
}

/// The same when the agent's program ends instead of its turn: a computer
/// about to sleep starts no other for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_unread_when_its_agent_ends_with_the_sleep_is_reported() {
    let rig = rig(None).await;
    let runtime = &rig.core.chat_runtime;
    runtime.require_canonical_commands();
    rig.send("message-1", GIVES_UP).await;
    rig.unread("message-2").await;
    let _parked = runtime.park().await.unwrap();
    let facts = rig.facts.lock().unwrap().clone();
    let ends = facts.iter().filter(|(id, _)| id == "message-2");
    let ends: Vec<_> = ends.map(|(_, state)| *state).collect();
    assert_eq!(ends, [LOST], "{facts:?}");
    rig.over().await;
}

impl Rig {
    /// A turn this computer started itself, as an Intern's opening, a report
    /// of a local thread or a wake: the server has no message for it.
    async fn own_turn(&self, message: &str, prompt: &str) {
        let had = self.prompts().len();
        self.send(message, prompt).await;
        self.until(|rig| rig.prompts().len() > had).await;
    }
    async fn until(&self, there: impl Fn(&Self) -> bool) {
        tokio::time::timeout(Duration::from_secs(10), async {
            while !there(self) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("it got that far");
    }
    /// The Stop `stop` as the server sends it when it knows of no turn:
    /// `aimed`, it names itself; otherwise it is for a message that is over.
    async fn stop_of_no_message(&self, stop: &str, place: i64, aimed: bool) {
        let now = chrono::Utc::now().timestamp_millis();
        self.stop_pressed_at(now, stop, place, aimed).await;
    }
    async fn stop_pressed_at(&self, at: i64, stop: &str, place: i64, aimed: bool) {
        let runtime = &self.core.chat_runtime;
        runtime.place(CHAT, stop, place).unwrap();
        let target = aimed.then_some((stop, stop));
        runtime.bind_interrupt(CHAT, stop, target).unwrap();
        let entry = SessionCommandEntry {
            id: stop.into(),
            payload: SessionCommandPayload::Interrupt {},
            issued_by: "cloud-mailbox:hmac-sha256:fixture".into(),
            issued_at: at,
            based_on: None,
            expires_at: Some(9_007_199_254_740_991),
            status: SessionCommandStatus::Pending,
            resolution: None,
        };
        runtime.admit(CHAT, entry, None).await.unwrap();
        runtime.drain(CHAT).await.unwrap();
        let commands = self.core.doc_host.open(CHAT).unwrap();
        self.until(|_| {
            let commands = commands.doc().read_commands().unwrap();
            let stop = commands.iter().find(|command| command.id == stop);
            stop.is_some_and(|stop| stop.status == SessionCommandStatus::Applied)
        })
        .await;
    }
}

/// ZAP-78, staging 2026-12-24, 3 of 3: Stop did nothing in the opening
/// conversation of a new Intern, and the whole reply ran.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_ends_a_turn_the_server_has_no_message_for() {
    let rig = rig(None).await;
    rig.core.chat_runtime.require_canonical_commands();
    rig.own_turn("own", TALKS_ON).await;
    // One pressed for a message that is over is not for this turn.
    rig.stop_of_no_message("late", 1, false).await;
    assert_eq!(rig.told(), 0);
    rig.stop_of_no_message("stop", 2, true).await;
    assert_eq!(rig.ended("own").await, State::Cancelled);
    assert_eq!(rig.told(), 1);
    // What is sent next runs.
    rig.core.chat_runtime.place(CHAT, "run-next", 3).unwrap();
    rig.send("next", "next").await;
    assert_eq!(rig.ended("next").await, State::Completed);
    rig.over().await;
}

/// The same Stop, late: a message sent after it runs already.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_of_no_message_never_hits_one_sent_after_it() {
    let rig = rig(None).await;
    let runtime = &rig.core.chat_runtime;
    runtime.require_canonical_commands();
    runtime.place(CHAT, "run-message-1", 2).unwrap();
    rig.send("message-1", SILENT).await;
    rig.until(|rig| !rig.prompts().is_empty()).await;
    rig.stop_of_no_message("stop", 1, true).await;
    assert_eq!(rig.told(), 0);
    // One sent before it, that the server did not list as running, ends.
    rig.stop_of_no_message("stop-2", 3, true).await;
    assert_eq!(rig.ended("message-1").await, State::Cancelled);
    rig.over().await;
}

/// It leaves an agent alone that only waits for the next message.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_of_no_message_leaves_a_waiting_agent_running() {
    let rig = Rig::with_a_warm_agent().await;
    rig.stop_of_no_message("stop", 5, true).await;
    assert_eq!(rig.told(), 0);
    rig.over().await;
}

/// The same Stop comes twice, as after a reconnect. It acted once: the turn
/// that runs by then goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_of_no_message_acts_once_however_often_it_comes() {
    let rig = rig(None).await;
    rig.core.chat_runtime.require_canonical_commands();
    let pressed = chrono::Utc::now().timestamp_millis() + 60_000;
    rig.own_turn("opening", SILENT).await;
    rig.stop_pressed_at(pressed, "stop", 1, true).await;
    assert_eq!(rig.ended("opening").await, State::Cancelled);
    rig.own_turn("wake", SILENT).await;
    rig.stop_pressed_at(pressed, "stop", 1, true).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(rig.told(), 1, "only the opening was stopped");
    rig.stop_pressed_at(pressed, "stop-2", 2, true).await;
    assert_eq!(rig.ended("wake").await, State::Cancelled);
    rig.over().await;
}

/// The opening ends by itself while its Stop is on the way, and the computer
/// starts its next turn, a report or an automation. The Stop is not for that.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_of_no_message_never_hits_a_turn_started_after_it() {
    let rig = rig(None).await;
    rig.core.chat_runtime.require_canonical_commands();
    rig.own_turn("opening", "answer").await;
    assert_eq!(rig.ended("opening").await, State::Completed);
    let pressed = chrono::Utc::now().timestamp_millis();
    tokio::time::sleep(Duration::from_millis(20)).await;
    rig.own_turn("report", SILENT).await;
    rig.stop_pressed_at(pressed, "stop", 1, true).await;
    assert_eq!(rig.told(), 0);
    // Its own Stop ends it.
    rig.stop_of_no_message("stop-2", 2, true).await;
    assert_eq!(rig.ended("report").await, State::Cancelled);
    rig.over().await;
}
