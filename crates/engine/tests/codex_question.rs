#![cfg(unix)]
//! INVARIANT SILENT-14: a question Codex asks without waiting for the answer
//! is a question like any other for the person and for the computer, whatever
//! Codex does meanwhile. Codex itself is the fixture of the providers' tests.
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use serde_json::{Value, json};
use zuse_doc::SessionCommandStatus;
use zuse_engine::{EngineCore, EngineProfile, HarnessRegistry, execution_progress::State};
use zuse_model::{MessagePart, MessageStatus};
use zuse_protocol::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SessionStatus,
    SteeringMode, UserInputQuestion,
};
use zuse_providers::{CodexHarness, Harness, HarnessError, RunControls};

const CHAT: &str = "chat";
const HEARD: &str = "> Which color?\n\nRed\n\n> Which name?\n\nAda";

fn codex() -> Arc<dyn Harness> {
    let fixture = "../providers/tests/fixtures/fake-codex-questions.sh";
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(fixture);
    Arc::new(CodexHarness::new().with_executable(fixture))
}

struct Rig {
    core: EngineCore,
    facts: Arc<Mutex<Vec<(String, State)>>>,
    harness: HarnessId,
    cwd: PathBuf,
}
impl Rig {
    fn new(dir: &Path, agent: Arc<dyn Harness>) -> Self {
        let harness = agent.id();
        let registry = HarnessRegistry::new();
        registry.register(agent);
        let profile = EngineProfile::legacy_personal(&dir.join("data"), "owner")
            .with_durable_command_commits()
            .with_managed_recovery();
        let core =
            EngineCore::assemble_with_profile(profile, Arc::new(registry), harness, None).unwrap();
        core.chat_runtime.require_canonical_commands();
        if core.workspace.chat(CHAT).unwrap().is_none() {
            let cwd = Some(dir.to_string_lossy().into_owned());
            core.workspace
                .create_chat(CHAT, None, Some(&core.device_id), None, cwd)
                .unwrap();
            core.workspace.rename_chat(CHAT, "Pre-titled").unwrap();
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
            harness,
            cwd: dir.to_owned(),
        }
    }

    async fn admit(&self, id: &str, payload: Value) {
        let entry = serde_json::from_value(json!({
            "id": id,
            "issuedBy": "cloud-mailbox:hmac-sha256:fixture",
            "issuedAt": chrono::Utc::now().timestamp_millis(),
            "expiresAt": 9_007_199_254_740_991i64,
            "status": "pending",
            "payload": payload,
        }));
        let chats = &self.core.chat_runtime;
        chats.admit(CHAT, entry.unwrap(), None).await.unwrap();
        chats.drain(CHAT).await.unwrap();
    }

    /// Ask Codex, and wait for the card.
    async fn ask(&self, scenario: &str) -> (String, Vec<UserInputQuestion>) {
        let log = self.cwd.join("log");
        std::fs::write(&log, "").unwrap();
        let prompt = format!("scenario:{scenario} log={}", log.display());
        let request = json!({
            "prompt": prompt, "cwd": self.cwd, "harness": self.harness, "model": "fixture",
            "sandbox": "workspace-write", "autoApprove": true, "attachments": [],
        });
        self.admit(
            "send-1",
            json!({"kind":"run","messageId":"1","request":request}),
        )
        .await;
        self.until("the question", || self.open().is_some()).await;
        self.until("waiting", || {
            self.status() == Some(SessionStatus::AwaitingInput)
        })
        .await;
        self.open().unwrap()
    }

    fn answer(&self, (request_id, questions): &(String, Vec<UserInputQuestion>)) -> Value {
        let answers: Vec<_> = questions
            .iter()
            .zip(["Red", "Ada"])
            .map(|(question, label)| json!({"questionId": question.id, "labels": [label]}))
            .collect();
        json!({"kind":"respondInput","requestId":request_id,"answers":answers})
    }

    fn parts(&self) -> Vec<MessagePart> {
        let chat = self.core.chat_runtime.reopen(CHAT).unwrap();
        let entries = chat.doc().read_entries().unwrap();
        entries.into_iter().flat_map(|entry| entry.parts).collect()
    }
    /// The card of a question still open.
    fn open(&self) -> Option<(String, Vec<UserInputQuestion>)> {
        self.parts().into_iter().find_map(|part| match part {
            MessagePart::Input {
                request_id,
                questions,
                resolved: false,
                ..
            } => Some((request_id, questions)),
            _ => None,
        })
    }
    fn errors(&self) -> Vec<String> {
        let error = |part| match part {
            MessagePart::Error { message, .. } => Some(message),
            _ => None,
        };
        self.parts().into_iter().filter_map(error).collect()
    }
    fn status(&self) -> Option<SessionStatus> {
        self.core.sessions.session_status(CHAT).map(|s| s.status)
    }
    fn outcome(&self, id: &str) -> Option<SessionCommandStatus> {
        let chat = self.core.chat_runtime.reopen(CHAT).unwrap();
        let commands = chat.doc().read_commands().unwrap();
        commands.into_iter().find(|c| c.id == id).map(|c| c.status)
    }
    fn ends(&self, message: &str) -> Vec<State> {
        let facts = self.facts.lock().unwrap();
        let of = facts.iter().filter(|(id, _)| id == message);
        of.map(|(_, state)| *state)
            .filter(|state| !matches!(state, State::Running | State::WaitingInput))
            .collect()
    }
    /// How often Codex was sent the answer, or anything else.
    fn inputs(&self) -> Vec<String> {
        let log = std::fs::read_to_string(self.cwd.join("log")).unwrap();
        log.lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter_map(|line| {
                let text = line.pointer("/params/input/0/text")?.as_str()?;
                Some(text.to_owned())
            })
            .collect()
    }
    async fn until(&self, what: &str, done: impl Fn() -> bool) {
        let wait = tokio::time::timeout(Duration::from_secs(15), async {
            while !done() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        });
        assert!(
            wait.await.is_ok(),
            "never {what}: {:?} {:?}",
            self.facts.lock().unwrap(),
            self.parts()
        );
    }
}

/// The computer sleeps with the question open: Codex's turn is over, was
/// ended because it only slept, or goes on. The answer given meanwhile is
/// heard once and the turn ends.
#[tokio::test(flavor = "multi_thread")]
async fn a_computer_sleeps_with_codexs_question_open() {
    for scenario in ["ends", "sleeps", "works", "command"] {
        let dir = tempfile::tempdir().unwrap();
        let rig = Rig::new(dir.path(), codex());
        let card = rig.ask(scenario).await;
        let runtime = &rig.core.chat_runtime;
        assert!(!runtime.any_working(), "{scenario}: a question is not work");
        let asleep = runtime.park().await.expect("it sleeps");
        assert_eq!(rig.open().unwrap().0, card.0, "{scenario}");
        runtime.resume(asleep).unwrap();
        rig.admit("answer", rig.answer(&card)).await;
        rig.until("over", || !rig.ends("1").is_empty()).await;
        rig.until("idle", || rig.status() == Some(SessionStatus::Idle))
            .await;
        assert_eq!(rig.ends("1"), [State::Completed], "{scenario}");
        assert_eq!(rig.inputs(), [HEARD], "{scenario}");
        assert_eq!(rig.outcome("answer"), Some(SessionCommandStatus::Applied));
        assert!(rig.open().is_none() && rig.errors().is_empty());
        rig.core.shutdown().await;
    }
}

/// The computer's software is replaced with the question open. The answer
/// goes to the same conversation as the next turn, once.
#[tokio::test(flavor = "multi_thread")]
async fn a_software_switch_keeps_codexs_question() {
    for scenario in ["ends", "sleeps", "works"] {
        let dir = tempfile::tempdir().unwrap();
        let before = Rig::new(dir.path(), codex());
        let card = before.ask(scenario).await;
        before.core.shutdown().await;
        assert_eq!(before.ends("1"), [], "{scenario}: it still waits");
        drop(before);

        let after = Rig::new(dir.path(), codex());
        assert_eq!(after.open().expect("still open").0, card.0, "{scenario}");
        for id in ["answer", "answer-again"] {
            after.admit(id, after.answer(&card)).await;
            // One device after the other: two at once have no order.
            let pending = Some(SessionCommandStatus::Pending);
            after.until("taken", || after.outcome(id) != pending).await;
        }
        after.until("over", || !after.ends("1").is_empty()).await;
        assert_eq!(after.ends("1"), [State::Completed], "{scenario}");
        assert_eq!(after.outcome("answer"), Some(SessionCommandStatus::Applied));
        let [heard] = &after.inputs()[..] else {
            panic!("{scenario}: {:?}", after.inputs())
        };
        assert!(heard.contains("Which color? — Red"), "{heard}");
        assert!(after.open().is_none() && after.errors().is_empty());
        after.core.shutdown().await;
    }
}

/// A person writes instead of answering. The card is closed on every device,
/// the message is answered, and an answer that comes too late says so.
#[tokio::test(flavor = "multi_thread")]
async fn a_message_closes_the_card_and_a_late_answer_is_not_lost_silently() {
    for scenario in ["ends", "sleeps", "works"] {
        let dir = tempfile::tempdir().unwrap();
        let rig = Rig::new(dir.path(), codex());
        let card = rig.ask(scenario).await;
        rig.admit(
            "send-2",
            json!({"kind":"steer","messageId":"2","prompt":"Something else"}),
        )
        .await;
        rig.until("answered", || !rig.ends("2").is_empty()).await;
        rig.until("closed", || rig.open().is_none()).await;
        rig.until("idle", || rig.status() == Some(SessionStatus::Idle))
            .await;
        assert_eq!(rig.inputs(), ["Something else"], "{scenario}");
        assert_eq!(rig.errors(), Vec::<String>::new(), "{scenario}");

        rig.admit("late", rig.answer(&card)).await;
        rig.until("refused", || {
            rig.outcome("late") == Some(SessionCommandStatus::Rejected)
        })
        .await;
        assert!(rig.errors()[0].starts_with("Your answer was not used"));
        assert_eq!(rig.status(), Some(SessionStatus::Idle), "{scenario}");
        assert_eq!(rig.inputs(), ["Something else"], "{scenario}");
        rig.core.shutdown().await;
    }
}

/// Asks, and closes its question only after it said that a message joined.
struct ClosesLate;
#[async_trait]
impl Harness for ClosesLate {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Closes late"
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
        _: RunRequest,
        mut controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let (events, stream) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            let say = |event| drop(events.send(Ok(event)));
            let question = (controls.request_input)(vec![UserInputQuestion {
                approval_prompt: None,
                approval: None,
                id: "q".into(),
                header: "Start".into(),
                question: "Where?".into(),
                options: vec![],
                prefill: None,
                multiline: false,
                multi_select: false,
                takes_files: false,
            }]);
            let message = controls.steering.recv().await.unwrap();
            say(AgentEvent::Steered {
                assistant_message_id: None,
                next_assistant_message_id: None,
                message_id: message.message_id,
            });
            say(AgentEvent::TextDelta {
                text: "On it".into(),
            });
            tokio::time::sleep(Duration::from_millis(200)).await;
            drop(question);
            tokio::time::sleep(Duration::from_millis(200)).await;
            say(AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: Some("session".into()),
            });
            controls.interrupt.cancelled().await;
        });
        let stream = futures::stream::unfold(stream, |mut events| async move {
            events.recv().await.map(|event| (event, events))
        });
        Ok(stream.boxed())
    }
}

/// The question's end and the message that closed it reach the engine on two
/// ways. Whichever comes first, the question is closed and the turn goes on.
#[tokio::test(flavor = "multi_thread")]
async fn a_question_closed_after_the_message_joined_is_closed() {
    let dir = tempfile::tempdir().unwrap();
    let rig = Rig::new(dir.path(), Arc::new(ClosesLate));
    rig.ask("none").await;
    rig.admit(
        "send-2",
        json!({"kind":"steer","messageId":"2","prompt":"Something else"}),
    )
    .await;
    rig.until("over", || !rig.ends("2").is_empty()).await;
    assert!(rig.open().is_none(), "{:?}", rig.parts());
    rig.until("idle", || rig.status() == Some(SessionStatus::Idle))
        .await;
    let chat = rig.core.chat_runtime.reopen(CHAT).unwrap();
    let writing = |status| status == Some(MessageStatus::Streaming);
    let entries = chat.doc().read_entries().unwrap();
    assert!(!entries.iter().any(|entry| writing(entry.status)));
    rig.core.shutdown().await;
}
