use super::*;
use crate::{EngineCore, HarnessRegistry};
use futures::{StreamExt, stream::BoxStream};
use tokio::sync::mpsc;
use zuse_doc::SessionCommandPayload;
use zuse_protocol::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SteeringMode, TodoItem, TodoStatus, ToolCall,
};
use zuse_providers::{Harness, HarnessError, RunControls};

const CHAT: &str = "chat-1";
const TITLE: &str = "Fix the login page";
const SECRET: &str = "Change the password check";
const WAIT: Duration = Duration::from_secs(20);

/// An agent that works until it is told to finish.
struct Patient(Arc<Notify>);

#[async_trait::async_trait]
impl Harness for Patient {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Patient"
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
        request: RunRequest,
        _controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let started = AgentEvent::SessionStarted {
            harness: HarnessId::Mock,
            model: "mock-1".into(),
            tools: vec![],
            cwd: request.cwd,
            session_id: "session".into(),
            assistant_message_id: "answer".into(),
        };
        let plan = AgentEvent::ToolCall {
            id: "plan".into(),
            call: ToolCall::Todo {
                items: vec![
                    TodoItem::new("Read the code", TodoStatus::Completed),
                    TodoItem::new(SECRET, TodoStatus::InProgress),
                ],
            },
        };
        let text = AgentEvent::TextDelta {
            text: "Done.".into(),
        };
        let done = AgentEvent::Done {
            status: DoneStatus::Completed,
            result: None,
            error: None,
            session_id: Some("session".into()),
        };
        let finish = self.0.clone();
        let rest = futures::stream::once(async move {
            finish.notified().await;
            futures::stream::iter([Ok(text), Ok(done)])
        })
        .flatten();
        Ok(futures::stream::iter([Ok(started), Ok(plan)])
            .chain(rest)
            .boxed())
    }
}

/// A server that passes on what it hears and knows the phones in `phones`.
struct Recorder {
    heard: mpsc::UnboundedSender<Report>,
    phones: Vec<String>,
}

#[async_trait::async_trait]
impl Server for Recorder {
    async fn report(&self, report: &Report) -> Result<Reported> {
        self.heard.send(report.clone())?;
        Ok(Reported {
            phones: self.phones.clone(),
        })
    }
}

fn key(byte: u8) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode([byte; 32])
}

fn follow(phone: &str, byte: u8) -> FollowPhone {
    FollowPhone {
        phone: phone.into(),
        key: Some(key(byte)),
    }
}

struct Fixture {
    _data: tempfile::TempDir,
    core: EngineCore,
    finish: Arc<Notify>,
    heard: mpsc::UnboundedReceiver<Report>,
}

/// A signed-in computer with one titled chat, whose server knows `phones`.
fn fixture(phones: &[&str]) -> Fixture {
    let data = tempfile::tempdir().unwrap();
    let finish = Arc::new(Notify::new());
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(Patient(finish.clone())));
    let core =
        EngineCore::assemble(data.path(), Arc::new(registry), HarnessId::Mock, None).unwrap();
    core.account.fixture_install("alice");
    core.workspace
        .create_chat(CHAT, None, Some(&core.device_id), None, Some("~".into()))
        .unwrap();
    core.workspace.rename_chat(CHAT, TITLE).unwrap();
    let (sender, heard) = mpsc::unbounded_channel();
    core.phone_progress.attach_to(
        CloudIdentity::workspace(core.auth()).with_account(Some(core.account.clone())),
        Recorder {
            heard: sender,
            phones: phones.iter().map(|phone| (*phone).to_owned()).collect(),
        },
    );
    Fixture {
        _data: data,
        core,
        finish,
        heard,
    }
}

impl Fixture {
    fn start(&self) {
        let request = RunRequest {
            plan: false,
            mcp: None,
            prompt: "Fix it".into(),
            harness: None,
            model: None,
            reasoning: None,
            model_options: Default::default(),
            cwd: "~".into(),
            sandbox: SandboxLevel::WorkspaceWrite,
            auto_approve: true,
            attachments: Vec::new(),
            worktree: None,
            resume: None,
        };
        let message = SessionCommandPayload::Run {
            request,
            message_id: "message".into(),
        };
        self.core.doc_host.queue_command(CHAT, message).unwrap();
    }

    /// The next report whose only chat is in `state`.
    async fn hear(&mut self, state: ProgressState) -> ReportedChat {
        let next = async {
            loop {
                let report = self.heard.recv().await.expect("still reporting");
                if let [chat] = report.chats.as_slice()
                    && chat.state == state
                {
                    return chat.clone();
                }
            }
        };
        tokio::time::timeout(WAIT, next).await.expect("no report")
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_following_phone_hears_a_run_start_and_finish() {
    let mut fixture = fixture(&["phone"]);
    fixture
        .core
        .phone_progress
        .follow(follow("phone", 1))
        .unwrap();
    fixture.start();
    let working = fixture.hear(ProgressState::Working).await;
    assert_eq!(working.id, CHAT);
    let open = |sealed: &Option<String>| {
        let key = Key::parse(&key(1)).unwrap();
        key.open(CHAT, sealed.as_deref().unwrap()).unwrap()
    };
    assert_eq!(open(&working.texts["phone"].title), TITLE);
    fixture.finish.notify_one();
    let done = fixture.hear(ProgressState::Done).await;
    assert!(done.since >= working.since);
    let run = done.run.as_ref().unwrap();
    assert_eq!((run.done, run.steps, run.agent.as_str()), (1, 2, "mock"));
    let steps = open(&done.texts["phone"].steps);
    assert_eq!(steps, format!("Read the code\n{SECRET}"));
    // Nothing but the phone can read what the chat is about.
    let sent = serde_json::to_string(&done).unwrap();
    assert!(!sent.contains(SECRET) && !sent.contains(TITLE));
    fixture.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_leaves_the_computer_until_a_phone_asks_for_it() {
    let mut fixture = fixture(&["phone"]);
    fixture.start();
    let quiet = tokio::time::timeout(Duration::from_secs(2), fixture.heard.recv()).await;
    assert!(quiet.is_err(), "reported without a phone: {quiet:?}");
    // It hears of the run that is already going.
    fixture
        .core
        .phone_progress
        .follow(follow("phone", 1))
        .unwrap();
    fixture.hear(ProgressState::Working).await;
    fixture.finish.notify_one();
    fixture.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_phone_the_account_no_longer_has_is_forgotten() {
    let mut fixture = fixture(&["kept"]);
    let progress = fixture.core.phone_progress.clone();
    progress.follow(follow("left", 1)).unwrap();
    progress.follow(follow("kept", 2)).unwrap();
    fixture.start();
    fixture.hear(ProgressState::Working).await;
    fixture.finish.notify_one();
    let done = fixture.hear(ProgressState::Done).await;
    assert_eq!(done.texts.keys().collect::<Vec<_>>(), ["kept"]);
    fixture.core.shutdown().await;
}

#[tokio::test]
async fn a_phone_is_kept_once_and_can_leave() {
    let fixture = fixture(&[]);
    let progress = &fixture.core.phone_progress;
    let kept = || -> Vec<(String, String)> {
        let followers = progress.inner.followers();
        followers.into_iter().map(|f| (f.phone, f.key)).collect()
    };
    progress.follow(follow("phone", 1)).unwrap();
    progress.follow(follow("phone", 2)).unwrap();
    assert_eq!(kept(), [("phone".to_owned(), key(2))]);
    for bad in [
        FollowPhone {
            phone: "phone".into(),
            key: Some("short".into()),
        },
        follow("", 1),
    ] {
        assert!(progress.follow(bad).is_err());
    }
    progress
        .follow(FollowPhone {
            phone: "phone".into(),
            key: None,
        })
        .unwrap();
    assert!(kept().is_empty());
    fixture.core.shutdown().await;
}

#[test]
fn a_chat_with_a_card_needs_the_person_and_the_lead_itself_works_unseen() {
    let now = Utc::now();
    let session = |chat: &str, status: &str| -> Session {
        serde_json::from_value(serde_json::json!({
            "chatId": chat, "deviceId": "here", "status": status, "updatedAt": now,
            "startedAt": now, "lastCompletedTurnAt": now,
        }))
        .unwrap()
    };
    let shown = now.timestamp_millis() - 1;
    let lead = LeadOnPhones {
        coordinator: Some("lead".into()),
        cards: [(CHAT.to_owned(), shown)].into(),
    };
    let state = |chat, status| {
        let state = shown_state(&session(chat, status), &lead, now)?;
        Some((state.0, state.1.timestamp_millis()))
    };
    assert_eq!(state(CHAT, "idle"), Some((ProgressState::Waiting, shown)));
    // It went on, whatever the card still says.
    assert_eq!(state(CHAT, "working").unwrap().0, ProgressState::Working);
    assert_eq!(state("other", "idle").unwrap().0, ProgressState::Done);
    assert_eq!(state("lead", "working"), None);
}
