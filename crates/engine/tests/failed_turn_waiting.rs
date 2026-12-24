#![cfg(unix)]
//! INVARIANT SILENT-12, for the agents that are programs of their own: a
//! message that waits when a turn fails runs next, in the order it was sent,
//! or is reported. It never stays taken with nobody working on it.
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use serde_json::json;
use zuse_doc::SessionCommandStatus;
use zuse_engine::{EngineCore, EngineProfile, HarnessRegistry, execution_progress::State};
use zuse_protocol::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SteeringMode,
};
use zuse_providers::{ClaudeHarness, Harness, HarnessError, RunControls};

/// Notes what it is asked. A message that says "fail" ends its program with an
/// error once the test lets it; any other is answered.
const CLI: &str = r#"#!/bin/sh
here=$(dirname "$0")
say() { printf '%s\n' "$1"; }
say '{"type":"system","subtype":"init","model":"fixture","tools":[],"cwd":"/tmp","session_id":"session"}'
while read -r line; do
  case "$line" in
    *'"request_id":"zuse_initialize"'*)
      say '{"type":"control_response","response":{"subtype":"success","request_id":"zuse_initialize","response":{}}}' ;;
    *'message '*)
      printf '%s\n' "$line" >> "$here/asked"
      case "$line" in
        *'please fail'*)
          while ! rm "$here/go" 2>/dev/null; do sleep 0.02; done
          say '{"type":"result","subtype":"error_during_execution","is_error":true,"result":"The model stopped responding","session_id":"session"}'
          exit 1 ;;
        *)
          say '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"done"}}}'
          say '{"type":"result","subtype":"success","result":"done","usage":{"input_tokens":1,"output_tokens":1},"session_id":"session"}' ;;
      esac ;;
  esac
done
"#;

/// How the first run of [`Failing`] ends once the test lets it.
#[derive(Clone, Copy, PartialEq)]
enum End {
    /// Its turn fails. It said it has each message as soon as it got it, as
    /// the agents with a message channel of their own do.
    AfterReceipts,
    /// It never started.
    NotStarted,
    /// Its process died before it said a word; the engine tries once more.
    Crashed,
    /// It answered, was handed the second message, and stopped listening: the
    /// engine puts another run in its place for the third.
    Deaf,
    /// It does not fail: it answered, and read the others along with the first
    /// message. It says so when each is handed over.
    ReadAlong,
    /// It closes its stream at a Stop, while the engine looks at that stream.
    Closes,
}
/// An agent whose first run ends like that. The next answer each message, but
/// work on a "long" one until they are stopped.
struct Failing {
    /// Holds a message on its way to a run, at the last step.
    hold: Arc<Hold>,
    end: End,
    release: Arc<tokio::sync::Notify>,
    asked: Arc<Mutex<Vec<String>>>,
}
#[derive(Clone, Copy, PartialEq)]
enum Place {
    /// About to get a run of its own.
    Run,
    /// About to join the one that runs.
    Join,
}
#[derive(Default)]
struct Hold {
    /// Set: hold the next message that comes here.
    at: Mutex<Option<Place>>,
    held: tokio::sync::Notify,
    go_on: (Mutex<bool>, std::sync::Condvar),
}
impl Hold {
    fn pass(&self, place: Place) {
        {
            let mut at = self.at.lock().unwrap();
            if *at != Some(place) {
                return;
            }
            *at = None;
        }
        self.held.notify_one();
        // This thread may be the one that drives the runtime's timers and io:
        // it hands that on before it blocks.
        tokio::task::block_in_place(|| {
            let (go_on, changed) = &self.go_on;
            let go_on = go_on.lock().unwrap();
            drop(changed.wait_while(go_on, |go_on| !*go_on).unwrap());
        });
    }
    fn release(&self) {
        *self.go_on.0.lock().unwrap() = true;
        self.go_on.1.notify_all();
    }
}
fn done(status: DoneStatus, error: Option<&str>) -> AgentEvent {
    AgentEvent::Done {
        status,
        result: None,
        error: error.map(Into::into),
        session_id: Some("session".into()),
    }
}
fn session_started(cwd: String) -> AgentEvent {
    AgentEvent::SessionStarted {
        harness: HarnessId::Mock,
        model: "fixture".into(),
        tools: vec![],
        cwd,
        session_id: "session".into(),
        assistant_message_id: "reply".into(),
    }
}
#[async_trait]
impl Harness for Failing {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Failing"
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
        self.hold.pass(Place::Run);
        None
    }
    fn validate_prompt(&self, _: &str) -> Result<(), HarnessError> {
        self.hold.pass(Place::Join);
        Ok(())
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        mut controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let (first, written) = {
            let mut asked = self.asked.lock().unwrap();
            // A new session gets the conversation in front of the message.
            let written = request.prompt.lines().last().unwrap_or_default();
            asked.push(written.to_owned());
            (asked.len() == 1, written.to_owned())
        };
        if first && self.end == End::NotStarted {
            self.release.notified().await;
            return Err(HarnessError::Protocol("no answer".into()));
        }
        if first && self.end == End::Closes {
            let (hold, stop) = (self.hold.clone(), controls.interrupt);
            let mut started = Some(session_started(request.cwd));
            return Ok(futures::stream::poll_fn(move |_| {
                if let Some(started) = started.take() {
                    return std::task::Poll::Ready(Some(Ok(started)));
                }
                hold.held.notify_one();
                tokio::task::block_in_place(|| {
                    while !stop.is_cancelled() {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                });
                std::task::Poll::Ready(None)
            })
            .boxed());
        }
        let (events, stream) = tokio::sync::mpsc::unbounded_channel();
        let (release, asked, end) = (self.release.clone(), self.asked.clone(), self.end);
        let say = move |event| drop(events.send(Ok(event)));
        tokio::spawn(async move {
            if first && end == End::Crashed {
                release.notified().await;
                let error = "the agent exited with exit status: 1";
                return say(done(DoneStatus::Errored, Some(error)));
            }
            say(session_started(request.cwd));
            if written.contains("long") {
                return controls.interrupt.cancelled().await;
            }
            if !first || matches!(end, End::Deaf | End::ReadAlong) {
                say(done(DoneStatus::Completed, None));
            }
            if first && end == End::Deaf {
                controls.steering.recv().await;
                drop(controls.steering);
                release.notify_one();
                return controls.interrupt.cancelled().await;
            }
            loop {
                tokio::select! {
                    biased;
                    _ = controls.interrupt.cancelled() => return,
                    Some(message) = controls.steering.recv() => {
                        if first {
                            let message_id = message.message_id.unwrap();
                            say(AgentEvent::DeliveryAcknowledged { message_id });
                            continue;
                        }
                        asked.lock().unwrap().push(message.prompt);
                        say(AgentEvent::Steered {
                            assistant_message_id: None,
                            next_assistant_message_id: None,
                            message_id: message.message_id,
                        });
                        say(done(DoneStatus::Completed, None));
                    }
                    _ = release.notified() => {
                        let error = "The model stopped responding";
                        return say(done(DoneStatus::Errored, Some(error)));
                    }
                }
            }
        });
        Ok(received(stream).boxed())
    }
}
fn received<T: Send + 'static>(
    events: tokio::sync::mpsc::UnboundedReceiver<T>,
) -> impl futures::Stream<Item = T> + Send {
    futures::stream::unfold(events, |mut events| async move {
        events.recv().await.map(|event| (event, events))
    })
}

struct Rig {
    core: EngineCore,
    facts: Arc<Mutex<Vec<(String, State)>>>,
    dir: tempfile::TempDir,
    harness: HarnessId,
}
impl Rig {
    /// `managed`: on a cloud computer, where the server starts a crashed turn
    /// again, not the engine.
    async fn new(managed: bool, harness: impl FnOnce(&Path) -> Arc<dyn Harness>) -> Self {
        Self::on(tempfile::tempdir().unwrap(), managed, harness)
    }
    /// The engine, maybe started again, with the files in `dir`.
    fn on(
        dir: tempfile::TempDir,
        managed: bool,
        harness: impl FnOnce(&Path) -> Arc<dyn Harness>,
    ) -> Self {
        let agent = harness(dir.path());
        let harness = agent.id();
        let registry = HarnessRegistry::new();
        registry.register(agent);
        let profile = EngineProfile::legacy_personal(&dir.path().join("data"), "owner")
            .with_durable_command_commits();
        let core = EngineCore::assemble_with_profile(
            if managed {
                profile.with_managed_recovery()
            } else {
                profile
            },
            Arc::new(registry),
            harness,
            None,
        )
        .unwrap();
        core.chat_runtime.require_canonical_commands();
        let cwd = Some(dir.path().to_string_lossy().into_owned());
        if core.workspace.chat("chat").unwrap().is_none() {
            core.workspace
                .create_chat("chat", None, Some(&core.device_id), None, cwd)
                .unwrap();
            core.workspace.rename_chat("chat", "Pre-titled").unwrap();
        }
        let facts: Arc<Mutex<Vec<(String, State)>>> = Arc::default();
        let observed = facts.clone();
        core.chat_runtime
            .set_execution_observer(Arc::new(move |fact| {
                let fact = (fact.message_id.clone(), fact.state);
                observed.lock().unwrap().push(fact);
                Ok(())
            }))
            .unwrap();
        Self {
            core,
            facts,
            dir,
            harness,
        }
    }
    async fn send(&self, message: &str, prompt: &str) {
        self.admit(message, self.run(message, prompt)).await;
        self.core.chat_runtime.drain("chat").await.unwrap();
    }
    fn run(&self, message: &str, prompt: &str) -> serde_json::Value {
        json!({"kind":"run","messageId":message,"request":{
            "prompt": prompt, "cwd": self.dir.path(), "harness": self.harness,
            "model": "fixture", "sandbox": "workspace-write", "autoApprove": false,
            "attachments": [],
        }})
    }
    /// On its own: a hold may block the task that hands a message over.
    fn admit(&self, id: &str, payload: serde_json::Value) -> impl Future<Output = ()> + use<> {
        let entry = serde_json::from_value(json!({
            "id": format!("send-{id}"),
            "issuedBy": "cloud-mailbox:hmac-sha256:fixture",
            "issuedAt": chrono::Utc::now().timestamp_millis(),
            "expiresAt": 9_007_199_254_740_991i64,
            "status": "pending",
            "payload": payload,
        }));
        let chats = self.core.chat_runtime.clone();
        let admitted =
            tokio::spawn(async move { chats.admit("chat", entry.unwrap(), None).await.unwrap() });
        async { admitted.await.unwrap() }
    }
    /// The same, once it is listed: a computer admits one after the other.
    async fn listed(
        &self,
        id: &str,
        payload: serde_json::Value,
    ) -> impl Future<Output = ()> + use<> {
        let admitted = self.admit(id, payload);
        let chat = self.core.chat_runtime.reopen("chat").unwrap();
        let id = format!("send-{id}");
        let listed = || {
            let commands = chat.doc().read_commands().unwrap();
            commands.iter().any(|command| command.id == id)
        };
        self.until("listed", listed).await;
        admitted
    }
    /// The place the server gave a command.
    fn place(&self, id: &str, place: i64) {
        let chats = &self.core.chat_runtime;
        chats.place("chat", &format!("send-{id}"), place).unwrap();
    }
    /// A Stop as the server sends it, for the turn of `message`; none when it
    /// knew of no turn.
    async fn stop(&self, message: Option<&str>, place: impl Into<Option<i64>>) {
        if let Some(place) = place.into() {
            self.place("stop", place);
        }
        let chats = &self.core.chat_runtime;
        let command = message.map(|message| format!("send-{message}"));
        chats
            .bind_interrupt("chat", "send-stop", command.as_deref().zip(message))
            .unwrap();
        self.admit("stop", json!({"kind":"interrupt"})).await;
        // It overtakes a message that is being handed over.
        let stopped = || {
            let chat = chats.reopen("chat").unwrap();
            let commands = chat.doc().read_commands().unwrap();
            let mut stops = commands.iter().filter(|command| command.id == "send-stop");
            stops.all(|stop| stop.status != SessionCommandStatus::Pending)
        };
        self.until("stopped", stopped).await;
    }
    /// What was said first of `message`.
    fn first(&self, message: &str) -> Option<State> {
        let facts = self.facts.lock().unwrap();
        let first = facts.iter().find(|(id, _)| id == message);
        first.map(|(_, state)| *state)
    }
    /// How the turn of `message` ended, each time somebody said so.
    fn ends(&self, message: &str) -> Vec<State> {
        let facts = self.facts.lock().unwrap();
        let of = facts.iter().filter(|(id, _)| id == message);
        of.map(|(_, state)| *state)
            .filter(|state| !matches!(state, State::Running | State::WaitingInput))
            .collect()
    }
    async fn until(&self, what: &str, done: impl Fn() -> bool) {
        let wait = tokio::time::timeout(Duration::from_secs(15), async {
            while !done() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        });
        let facts = || self.facts.lock().unwrap().clone();
        assert!(wait.await.is_ok(), "never {what}: {:?}", facts());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn messages_waiting_when_a_program_fails_run_next() {
    use std::os::unix::fs::PermissionsExt;
    const SENT: [(&str, &str); 6] = [
        ("1", "message 1, please fail"),
        ("2", "message 2, please fail"),
        ("3", "message 3"),
        ("4", "message 4"),
        ("5", "message 5"),
        ("6", "message 6"),
    ];
    let rig = Rig::new(true, |dir| {
        let cli = dir.join("claude");
        std::fs::write(&cli, CLI).unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
        Arc::new(ClaudeHarness::new().with_executable(cli))
    })
    .await;
    let asked = || std::fs::read_to_string(rig.dir.path().join("asked")).unwrap_or_default();
    for (message, prompt) in SENT {
        rig.send(message, prompt).await;
        if message == "1" {
            rig.until("asked", || !asked().is_empty()).await;
        }
    }
    for failing in ["message 1", "message 2"] {
        rig.until("asked again", || asked().contains(failing)).await;
        std::fs::write(rig.dir.path().join("go"), "").unwrap();
    }
    let all = || {
        SENT.iter()
            .all(|(message, _)| !rig.ends(message).is_empty())
    };
    rig.until("over", all).await;
    rig.core.shutdown().await;
    for (index, (message, _)) in SENT.iter().enumerate() {
        let ends = rig.ends(message);
        let [end] = ends[..] else {
            panic!("{message}: {ends:?}")
        };
        if index < 2 {
            assert!(matches!(end, State::Failed(_)), "{message}: {end:?}");
        } else {
            assert_eq!(end, State::Completed, "{message}");
        }
    }
    let asked = asked();
    let order: Vec<_> = asked
        .lines()
        .map(|line| {
            let mut of = SENT.iter().filter(|(_, prompt)| line.contains(prompt));
            of.next_back().unwrap().0
        })
        .collect();
    assert_eq!(order, SENT.map(|(message, _)| message));
}

/// Three messages for an agent whose first run ends in one of the ways above:
/// how each of them ended, and what the agent was asked.
async fn fail_first(end: End) -> (Vec<Vec<State>>, Vec<String>) {
    const SENT: [&str; 3] = ["1", "2", "3"];
    let (release, asked) = (Arc::new(tokio::sync::Notify::new()), Arc::default());
    let agent = Failing {
        hold: Arc::default(),
        end,
        release: release.clone(),
        asked: Arc::clone(&asked),
    };
    let rig = Rig::new(end != End::Crashed, |_| Arc::new(agent)).await;
    for message in SENT {
        rig.send(message, message).await;
        if message == "1" {
            rig.until("asked", || !asked.lock().unwrap().is_empty())
                .await;
        }
        if message == "2" && end == End::Deaf {
            release.notified().await;
        }
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    release.notify_one();
    let all = || SENT.iter().all(|message| !rig.ends(message).is_empty());
    rig.until("over", all).await;
    rig.core.shutdown().await;
    let asked = asked.lock().unwrap().clone();
    (SENT.map(|message| rig.ends(message)).into(), asked)
}

/// What an agent says it has when its turn fails ended with that turn.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_an_agent_took_before_its_turn_failed_is_reported() {
    let (ends, asked) = fail_first(End::AfterReceipts).await;
    for ends in &ends {
        assert!(matches!(ends[..], [State::Failed(_)]), "{ends:?}");
    }
    assert_eq!(asked, ["1"]);
}
#[tokio::test(flavor = "multi_thread")]
async fn messages_waiting_when_a_program_does_not_start_run_next() {
    let (ends, asked) = fail_first(End::NotStarted).await;
    assert!(
        matches!(ends[0][..], [State::OutcomeUnknown(_)]),
        "{ends:?}"
    );
    assert_eq!(ends[1..], [[State::Completed], [State::Completed]]);
    assert_eq!(asked, ["1", "2", "3"]);
}
#[tokio::test(flavor = "multi_thread")]
async fn messages_waiting_when_a_program_crashes_run_after_its_second_attempt() {
    let (ends, asked) = fail_first(End::Crashed).await;
    assert_eq!(ends, [[State::Completed]; 3]);
    assert_eq!(asked, ["1", "1", "2", "3"]);
}
/// Replacing a run is no Stop: nobody cancelled what it was handed.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_a_replaced_program_did_not_read_runs_next() {
    let (ends, asked) = fail_first(End::Deaf).await;
    assert_eq!(ends, [[State::Completed]; 3]);
    assert_eq!(asked, ["1", "2", "3"]);
}
/// A receipt with no turn running is for the last one, and ends as it did.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_an_agent_read_along_ends_with_the_turn_that_read_it() {
    let (ends, asked) = fail_first(End::ReadAlong).await;
    assert_eq!(ends, [[State::Completed]; 3]);
    assert_eq!(asked, ["1"]);
}

/// INVARIANT SILENT-12: a Stop also ends what waits after a failed turn and is
/// with no run yet. Each is reported as stopped, none runs, and a message sent
/// after the Stop does. `target`: the message the Stop is for; none for the
/// chat's own. `held`: `Run` holds the first of the waiting, `Join` the second.
async fn stop_while_handed_over(target: Option<&str>, held: Place) {
    const WAITING: [&str; 3] = ["2", "3", "4"];
    let (release, asked) = (Arc::new(tokio::sync::Notify::new()), Arc::default());
    let hold = Arc::<Hold>::default();
    let agent = Failing {
        hold: hold.clone(),
        end: End::NotStarted,
        release: release.clone(),
        asked: Arc::clone(&asked),
    };
    let rig = Rig::new(true, |_| Arc::new(agent)).await;
    let sessions = &rig.core.sessions;
    rig.send("1", "1").await;
    rig.until("asked", || !asked.lock().unwrap().is_empty())
        .await;
    for (message, prompt) in WAITING.into_iter().zip(["2 long", "3", "4"]) {
        rig.send(message, prompt).await;
    }
    *hold.at.lock().unwrap() = Some(held);
    release.notify_one();
    tokio::time::timeout(Duration::from_secs(10), hold.held.notified())
        .await
        .expect("the next message is handed over");
    match target {
        Some(message) => sessions.stop_admitted_message("chat", message, None).await,
        None => sessions.interrupt("chat").await,
    }
    .unwrap();
    hold.release();
    rig.send("5", "5").await;
    let all = ["1", "2", "3", "4", "5"];
    let over = || all.iter().all(|message| !rig.ends(message).is_empty());
    let what = format!("over after a Stop for {target:?}");
    rig.until(&what, over).await;
    rig.core.shutdown().await;
    for message in WAITING {
        let ends = rig.ends(message);
        assert_eq!(ends, [State::Cancelled], "{target:?}, {message}");
        // The server offers Retry for one that was stopped and never started.
        let has_run = held == Place::Join && message == "2";
        let started = rig
            .facts
            .lock()
            .unwrap()
            .contains(&(message.into(), State::Running));
        assert!(has_run || !started, "{target:?}, {message}");
    }
    assert_eq!(rig.ends("5"), [State::Completed]);
    let asked = asked.lock().unwrap().clone();
    // The one with a run may have got that far.
    let asked: Vec<_> = asked
        .iter()
        .filter(|asked| held == Place::Run || *asked != "2 long")
        .collect();
    assert_eq!(asked, ["1", "5"]);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_while_the_first_waiting_message_is_handed_over_ends_them_all() {
    // The chat's Stop, one for the message handed over, one for a message
    // behind it, and one for the turn that failed just before it arrived.
    for target in [None, Some("2"), Some("4"), Some("1")] {
        stop_while_handed_over(target, Place::Run).await;
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_once_the_first_waiting_message_has_its_run_ends_the_rest() {
    for target in [None, Some("2"), Some("3")] {
        stop_while_handed_over(target, Place::Join).await;
    }
}

/// A message meant for a run that ended meanwhile, and whose waiting message
/// has the next one: it joins that run, and neither ends it nor runs beside it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_message_for_a_run_that_just_failed_goes_behind_the_one_that_waited() {
    let release = Arc::new(tokio::sync::Notify::new());
    let asked = Arc::<Mutex<Vec<String>>>::default();
    let hold = Arc::<Hold>::default();
    let agent = Failing {
        hold: hold.clone(),
        end: End::NotStarted,
        release: release.clone(),
        asked: Arc::clone(&asked),
    };
    let rig = Rig::new(true, |_| Arc::new(agent)).await;
    rig.send("1", "1").await;
    rig.until("asked", || !asked.lock().unwrap().is_empty())
        .await;
    rig.send("2", "2 long").await;
    *hold.at.lock().unwrap() = Some(Place::Join);
    // On its own: the hold may block the task that sends.
    let next_run = tokio::spawn({
        let asked = asked.clone();
        async move {
            hold.held.notified().await;
            release.notify_one();
            let has_run = async {
                while asked.lock().unwrap().len() < 2 {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            };
            let has_run = tokio::time::timeout(Duration::from_secs(15), has_run).await;
            hold.release();
            has_run
        }
    });
    rig.send("3", "3").await;
    let has_run = next_run.await.unwrap();
    has_run.expect("the message that waited runs next");
    assert_eq!(rig.ends("2"), []);
    rig.core.sessions.interrupt("chat").await.unwrap();
    let over = || ["2", "3"].iter().all(|id| !rig.ends(id).is_empty());
    rig.until("stopped", over).await;
    rig.core.shutdown().await;
    assert_eq!(rig.ends("2"), [State::Cancelled]);
    assert_eq!(rig.ends("3"), [State::Cancelled]);
    assert_eq!(*asked.lock().unwrap(), ["1", "2 long"]);
}

/// INVARIANT SILENT-12: an agent that closes its stream at a Stop was stopped,
/// also when the engine sees the stream's end first. It is no crash, which
/// would run the message again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_the_agent_answers_at_once_is_no_crash() {
    for managed in [true, false] {
        let asked = Arc::<Mutex<Vec<String>>>::default();
        let hold = Arc::<Hold>::default();
        let agent = Failing {
            hold: hold.clone(),
            end: End::Closes,
            release: Arc::default(),
            asked: Arc::clone(&asked),
        };
        let rig = Rig::new(managed, |_| Arc::new(agent)).await;
        rig.send("1", "1").await;
        tokio::time::timeout(Duration::from_secs(10), hold.held.notified())
            .await
            .expect("the engine waits for the agent");
        rig.core.sessions.interrupt("chat").await.unwrap();
        rig.until("over", || !rig.ends("1").is_empty()).await;
        rig.core.shutdown().await;
        assert_eq!(rig.ends("1"), [State::Cancelled], "managed: {managed}");
        assert_eq!(*asked.lock().unwrap(), ["1"], "managed: {managed}");
    }
}

/// INVARIANT SILENT-13: a Stop ends each message the server placed before it and
/// no agent has started, wherever that stands: the server has them as stopped.
/// One placed after it runs, also if it got here first. `joins`: the messages
/// were sent into the turn. `first`: the Stop is here before one it ends.
async fn stop_by_place(joins: bool, first: bool) {
    let case = format!("joins: {joins}, first: {first}");
    let asked = Arc::<Mutex<Vec<String>>>::default();
    let hold = Arc::<Hold>::default();
    let agent = Failing {
        hold: hold.clone(),
        end: End::AfterReceipts,
        release: Arc::default(),
        asked: Arc::clone(&asked),
    };
    let rig = Rig::new(true, |_| Arc::new(agent)).await;
    let sent = |message: &str| {
        if joins {
            json!({"kind":"steer","messageId":message,"prompt":message})
        } else {
            rig.run(message, message)
        }
    };
    rig.place("1", 1);
    rig.send("1", "1 long").await;
    rig.until("asked", || !asked.lock().unwrap().is_empty())
        .await;
    *hold.at.lock().unwrap() = Some(Place::Join);
    let placed = [("2", 2), ("3", 3), ("late", 4), ("after", 6), ("again", 7)];
    for (message, place) in placed {
        rig.place(message, place);
    }
    // One is being handed over, one waits for that.
    let mut admitted = vec![rig.listed("2", sent("2")).await];
    tokio::time::timeout(Duration::from_secs(10), hold.held.notified())
        .await
        .expect("the message is handed over");
    admitted.push(rig.listed("3", sent("3")).await);
    admitted.push(rig.listed("after", rig.run("after", "after")).await);
    // A Retry of the first.
    let again = || rig.listed("again", rig.run("2", "again"));
    if first {
        admitted.push(again().await);
    } else {
        admitted.push(rig.listed("late", sent("late")).await);
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    rig.stop(Some("1"), 5).await;
    rig.until("stopped", || !rig.ends("1").is_empty()).await;
    if first {
        admitted.push(rig.listed("late", sent("late")).await);
    } else {
        admitted.push(again().await);
    }
    hold.release();
    futures::future::join_all(admitted).await;
    let ended = ["2", "3", "late"];
    let over = || {
        let mut all = ended.iter().chain(&["after"]);
        all.all(|message| !rig.ends(message).is_empty()) && rig.ends("2").len() > 1
    };
    rig.until(&case, over).await;
    rig.core.shutdown().await;
    assert_eq!(rig.ends("1"), [State::Cancelled], "{case}");
    for message in ended {
        let retried: &[_] = if message == "2" {
            &[State::Completed]
        } else {
            &[]
        };
        let ends = rig.ends(message);
        assert_eq!(ends[0], State::Cancelled, "{message}, {case}");
        assert_eq!(&ends[1..], retried, "{message}, {case}");
        // The server offers Retry for one that never started.
        assert_eq!(rig.first(message), Some(State::Cancelled), "{case}");
    }
    assert_eq!(rig.ends("after"), [State::Completed], "{case}");
    let asked = asked.lock().unwrap().clone();
    assert_eq!(asked, ["1 long", "after", "again"], "{case}");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_ends_what_was_on_its_way_into_the_stopped_turn() {
    for first in [false, true] {
        stop_by_place(true, first).await;
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_ends_what_was_on_its_way_after_the_stopped_turn() {
    for first in [false, true] {
        stop_by_place(false, first).await;
    }
}

/// SILENT-13: a Stop that was for nothing ends nothing on its way, and neither
/// does one from before the message.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_of_something_else_ends_nothing_on_its_way() {
    for (target, place) in [(None, 3), (Some("1"), 1)] {
        let hold = Arc::<Hold>::default();
        let agent = Failing {
            hold: hold.clone(),
            end: End::ReadAlong,
            release: Arc::default(),
            asked: Arc::default(),
        };
        let rig = Rig::new(true, |_| Arc::new(agent)).await;
        rig.place("1", 0);
        rig.send("1", "1").await;
        rig.until("over", || !rig.ends("1").is_empty()).await;
        *hold.at.lock().unwrap() = Some(Place::Join);
        rig.place("2", 2);
        let admitted = rig.admit("2", rig.run("2", "2"));
        tokio::time::timeout(Duration::from_secs(10), hold.held.notified())
            .await
            .expect("the message is handed over");
        rig.stop(target, place).await;
        hold.release();
        admitted.await;
        rig.until("over", || !rig.ends("2").is_empty()).await;
        rig.core.shutdown().await;
        assert_eq!(rig.ends("2"), [State::Completed], "{target:?}");
    }
}

/// SILENT-13: the run has both messages already when the Stop gets here. It ends
/// only the one the server put before it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_message_sent_after_the_stop_runs_although_the_stopped_run_had_it() {
    let asked = Arc::<Mutex<Vec<String>>>::default();
    let agent = Failing {
        hold: Arc::default(),
        end: End::AfterReceipts,
        release: Arc::default(),
        asked: Arc::clone(&asked),
    };
    let rig = Rig::new(true, |_| Arc::new(agent)).await;
    rig.place("1", 1);
    rig.send("1", "1 long").await;
    rig.until("asked", || !asked.lock().unwrap().is_empty())
        .await;
    for (message, place) in [("after", 6), ("before", 2)] {
        rig.place(message, place);
        rig.send(message, message).await;
    }
    rig.stop(Some("1"), 5).await;
    let over = || {
        let all = ["1", "before", "after"];
        all.iter().all(|message| !rig.ends(message).is_empty())
    };
    rig.until("over", over).await;
    rig.core.shutdown().await;
    assert_eq!(rig.ends("before"), [State::Cancelled]);
    assert_eq!(rig.first("before"), Some(State::Cancelled));
    assert_eq!(rig.ends("after"), [State::Completed]);
    assert_eq!(*asked.lock().unwrap(), ["1 long", "after"]);
}

/// SILENT-13: the engine starts again after the Stop, with messages it had taken
/// and not started. `placed`: admitted by software that keeps their places;
/// earlier software kept only the list they stand in.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_still_counts_after_a_restart_of_the_engine() {
    for placed in [true, false] {
        let asked = Arc::<Mutex<Vec<String>>>::default();
        let agent = || {
            Arc::new(Failing {
                hold: Arc::default(),
                end: End::ReadAlong,
                release: Arc::default(),
                asked: Arc::clone(&asked),
            })
        };
        let rig = Rig::new(true, |_| agent()).await;
        rig.core.chat_runtime.require_preparation();
        if placed {
            rig.place("before", 2);
            rig.place("after", 6);
        }
        rig.admit("before", rig.run("before", "before")).await;
        rig.stop(Some("1"), placed.then_some(5)).await;
        rig.admit("after", rig.run("after", "after")).await;
        rig.core.shutdown().await;
        let Rig { core, dir, .. } = rig;
        drop(core);

        let rig = Rig::on(dir, true, |_| agent());
        rig.core.chat_runtime.drain("chat").await.unwrap();
        let over = || {
            let all = ["before", "after"];
            all.iter().all(|message| !rig.ends(message).is_empty())
        };
        rig.until("over", over).await;
        rig.core.shutdown().await;
        let case = format!("placed: {placed}");
        assert_eq!(rig.ends("before"), [State::Cancelled], "{case}");
        assert_eq!(rig.ends("after"), [State::Completed], "{case}");
        assert_eq!(*asked.lock().unwrap(), ["after"], "{case}");
    }
}
