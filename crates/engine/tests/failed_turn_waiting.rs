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
}
/// An agent whose first run ends like that. The next answer each message.
struct Failing {
    end: End,
    release: Arc<tokio::sync::Notify>,
    asked: Arc<Mutex<Vec<String>>>,
}
fn done(status: DoneStatus, error: Option<&str>) -> AgentEvent {
    AgentEvent::Done {
        status,
        result: None,
        error: error.map(Into::into),
        session_id: Some("session".into()),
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
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        request: RunRequest,
        mut controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let first = {
            let mut asked = self.asked.lock().unwrap();
            // A new session gets the conversation in front of the message.
            let written = request.prompt.lines().last().unwrap_or_default();
            asked.push(written.to_owned());
            asked.len() == 1
        };
        if first && self.end == End::NotStarted {
            self.release.notified().await;
            return Err(HarnessError::Protocol("no answer".into()));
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
            say(AgentEvent::SessionStarted {
                harness: HarnessId::Mock,
                model: "fixture".into(),
                tools: vec![],
                cwd: request.cwd,
                session_id: "session".into(),
                assistant_message_id: "reply".into(),
            });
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
        let dir = tempfile::tempdir().unwrap();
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
        core.workspace
            .create_chat("chat", None, Some(&core.device_id), None, cwd)
            .unwrap();
        core.workspace.rename_chat("chat", "Pre-titled").unwrap();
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
        let entry = serde_json::from_value(json!({
            "id": format!("send-{message}"),
            "issuedBy": "cloud-mailbox:hmac-sha256:fixture",
            "issuedAt": chrono::Utc::now().timestamp_millis(),
            "expiresAt": 9_007_199_254_740_991i64,
            "status": "pending",
            "payload": {"kind":"run","messageId":message,"request":{
                "prompt": prompt, "cwd": self.dir.path(), "harness": self.harness,
                "model": "fixture", "sandbox": "workspace-write", "autoApprove": false,
                "attachments": [],
            }},
        }))
        .unwrap();
        let chats = &self.core.chat_runtime;
        chats.admit("chat", entry, None).await.unwrap();
        chats.drain("chat").await.unwrap();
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
