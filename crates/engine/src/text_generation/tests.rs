use std::sync::Mutex;

use futures::stream::BoxStream;
use serde_json::json;
use zuse_protocol::{SteeringMode, TitleSettings};
use zuse_providers::{Harness, HarnessError};

use super::rules::Rules;
use super::*;

/// What a scripted agent does with one request.
#[derive(Clone, Copy)]
enum Step {
    Say(&'static str),
    UseTool,
    Fail(&'static str),
    Hang,
}

struct Agent {
    id: HarnessId,
    models: Vec<&'static str>,
    steps: Mutex<Vec<Step>>,
    requests: Mutex<Vec<RunRequest>>,
    interrupts: Mutex<Vec<CancellationToken>>,
}

impl Agent {
    fn new(id: HarnessId, models: &[&'static str], steps: &[Step]) -> Arc<Self> {
        Arc::new(Self {
            id,
            models: models.to_vec(),
            steps: Mutex::new(steps.to_vec()),
            requests: Mutex::default(),
            interrupts: Mutex::default(),
        })
    }
    fn asked(&self) -> Vec<Option<String>> {
        let requests = self.requests.lock().unwrap();
        requests.iter().map(|r| r.model.clone()).collect()
    }
}

#[async_trait::async_trait]
impl Harness for Agent {
    fn id(&self) -> HarnessId {
        self.id
    }
    fn display_name(&self) -> &str {
        "Scripted"
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::StepBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[ReasoningLevel::Minimal]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        let model = |id: &&str| Model {
            id: id.to_string(),
            label: id.to_string(),
            description: None,
            reasoning_levels: vec![],
            options: vec![],
            unlimited: false,
        };
        Ok(self.models.iter().map(model).collect())
    }
    async fn run(
        &self,
        _request: RunRequest,
        _controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        panic!("text must never be written by an ordinary run, which has tools");
    }
    async fn run_isolated(
        &self,
        request: RunRequest,
        controls: RunControls,
        _instructions: &'static str,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        self.requests.lock().unwrap().push(request);
        self.interrupts.lock().unwrap().push(controls.interrupt);
        let done = |status, error| AgentEvent::Done {
            status,
            result: None,
            error,
            session_id: None,
        };
        let step = self.steps.lock().unwrap().remove(0);
        let events = match step {
            Step::Say(text) => vec![
                AgentEvent::TextDelta { text: text.into() },
                done(DoneStatus::Completed, None),
            ],
            Step::UseTool => vec![AgentEvent::ToolCall {
                id: "1".into(),
                call: zuse_protocol::ToolCall::Exec {
                    command: "ls".into(),
                },
            }],
            Step::Fail(reason) => vec![done(DoneStatus::Errored, Some(reason.into()))],
            Step::Hang => return Ok(futures::stream::pending().boxed()),
        };
        Ok(futures::stream::iter(events.into_iter().map(Ok)).boxed())
    }
}

struct Team(Option<serde_json::Value>);

#[async_trait::async_trait]
impl ModelRules for Team {
    async fn current(&self) -> Result<Rules, TextError> {
        Ok(Rules(self.0.clone()))
    }
}

fn texts(agents: &[&Arc<Agent>], allowed: Option<&[&str]>) -> TextGenerator {
    let registry = HarnessRegistry::new();
    for agent in agents {
        registry.register(Arc::clone(agent) as Arc<dyn Harness>);
    }
    let policy = allowed.map(|models| json!({"allowedModels": models}));
    TextGenerator {
        registry: Arc::new(registry),
        rules: Arc::new(Team(policy)),
    }
}

fn chat(harness: HarnessId, model: &str) -> Conversation {
    Conversation {
        harness,
        model: Some(model.into()),
        model_options: Default::default(),
    }
}

fn task(conversation: &Conversation) -> Task<'_> {
    Task {
        conversation,
        writer: Writer::Chosen,
        patience: Patience::Waiting,
        instructions: "Write.",
        input: "input",
    }
}

const CODEX: HarnessId = HarnessId::Codex;
const CLAUDE: HarnessId = HarnessId::ClaudeCode;
const MODELS: &[&str] = &["large", "tiny-mini", "medium"];

#[tokio::test]
async fn the_chats_agent_writes_with_its_cheapest_model_in_an_empty_folder() {
    let agent = Agent::new(CODEX, MODELS, &[Step::Say("hello")]);
    let texts = texts(&[&agent], None);
    let chat = chat(CODEX, "large");
    assert_eq!(texts.write(task(&chat)).await.unwrap(), "hello");
    assert_eq!(agent.asked(), [Some("tiny-mini".into())]);
    let request = agent.requests.lock().unwrap()[0].clone();
    assert!(request.mcp.is_none() && !request.auto_approve && request.resume.is_none());
    assert!(
        request
            .cwd
            .starts_with(std::env::temp_dir().to_str().unwrap())
    );
}

#[tokio::test]
async fn the_agent_and_model_chosen_in_settings_win() {
    let own = Agent::new(CODEX, MODELS, &[]);
    let other = Agent::new(CLAUDE, MODELS, &[Step::Say("hello")]);
    let texts = texts(&[&own, &other], None);
    let settings = TitleSettings {
        harness: Some(CLAUDE),
        model: Some("large".into()),
        git_instructions: None,
    };
    texts.registry.set_title_settings(settings).unwrap();
    texts.write(task(&chat(CODEX, "medium"))).await.unwrap();
    assert_eq!(other.asked(), [Some("large".into())]);
    assert!(own.asked().is_empty());
}

#[tokio::test]
async fn a_chat_whose_agent_cannot_write_borrows_one_that_can() {
    let own = Agent::new(HarnessId::Cursor, MODELS, &[]);
    let other = Agent::new(CODEX, MODELS, &[Step::Say("hello")]);
    let chat = chat(HarnessId::Cursor, "large");
    texts(&[&own, &other], None)
        .write(task(&chat))
        .await
        .unwrap();
    assert_eq!(other.asked(), [Some("tiny-mini".into())]);
    let alone = texts(&[&own], None);
    assert_eq!(alone.write(task(&chat)).await, Err(TextError::NoAgent));
}

#[tokio::test]
async fn zuses_own_agent_spends_the_chats_model_only_when_asked() {
    let agent = Agent::new(HarnessId::Zuse, MODELS, &[Step::Say("hello")]);
    let texts = texts(&[&agent], None);
    let chat = chat(HarnessId::Zuse, "large");
    let background = Task {
        patience: Patience::Background,
        ..task(&chat)
    };
    assert_eq!(texts.write(background).await, Err(TextError::NoAgent));
    texts.write(task(&chat)).await.unwrap();
    assert_eq!(agent.asked(), [Some("large".into())]);
}

#[tokio::test]
async fn a_teams_allowed_models_apply() {
    let agent = Agent::new(CODEX, MODELS, &[Step::Say("hello")]);
    let chat = chat(CODEX, "large");
    // The cheapest of what is left.
    texts(&[&agent], Some(&["medium"]))
        .write(task(&chat))
        .await
        .unwrap();
    assert_eq!(agent.asked(), [Some("medium".into())]);
    // A choice made before the rule is refused, not swapped.
    let texts = texts(&[&agent], Some(&["medium"]));
    let settings = TitleSettings {
        harness: Some(CODEX),
        model: Some("large".into()),
        git_instructions: None,
    };
    texts.registry.set_title_settings(settings).unwrap();
    assert_eq!(
        texts.write(task(&chat)).await,
        Err(TextError::NotAllowed("large".into()))
    );
    assert_eq!(agent.asked().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_failed_request_is_tried_again_and_a_tool_call_is_a_failure() {
    let steps = [Step::UseTool, Step::Fail("busy"), Step::Say("hello")];
    let agent = Agent::new(CODEX, MODELS, &steps);
    let chat = chat(CODEX, "large");
    let text = texts(&[&agent], None).write(task(&chat)).await;
    assert_eq!(text.unwrap(), "hello");

    let agent = Agent::new(CODEX, MODELS, &[Step::Fail("quota\nmore"); 3]);
    let error = texts(&[&agent], None).write(task(&chat)).await;
    assert_eq!(error, Err(TextError::Failed("quota".into())));
}

#[tokio::test(start_paused = true)]
async fn someone_waiting_waits_a_minute_and_cancelling_stops_the_agent() {
    let agent = Agent::new(CODEX, MODELS, &[Step::Hang, Step::Hang]);
    let texts = texts(&[&agent], None);
    let chat = chat(CODEX, "large");
    let started = tokio::time::Instant::now();
    assert_eq!(texts.write(task(&chat)).await, Err(TextError::TimedOut));
    assert_eq!(started.elapsed().as_secs(), 60);

    let cancelled = tokio::time::timeout(Duration::from_secs(1), texts.write(task(&chat))).await;
    assert!(cancelled.is_err());
    let interrupts = agent.interrupts.lock().unwrap();
    assert_eq!(interrupts.len(), 2);
    assert!(interrupts.iter().all(CancellationToken::is_cancelled));
}

#[tokio::test]
async fn input_is_bounded_whatever_the_caller_sends() {
    let agent = Agent::new(CODEX, MODELS, &[Step::Say("hello")]);
    let long = "é".repeat(MAX_INPUT * 2);
    let chat = chat(CODEX, "large");
    let long = Task {
        input: &long,
        ..task(&chat)
    };
    texts(&[&agent], None).write(long).await.unwrap();
    let prompt = agent.requests.lock().unwrap()[0].prompt.clone();
    assert!(prompt.chars().count() < MAX_INPUT + 100);
    assert!(prompt.ends_with("[cut here]"));
}

#[test]
fn replies_are_read_out_of_prose_and_fences() {
    let read = |raw| json_reply::<serde_json::Value>(raw);
    assert_eq!(
        read("Here:\n```json\n{\"a\": 1}\n```"),
        Some(json!({"a": 1}))
    );
    assert_eq!(read("Limit reached"), None);
    assert_eq!(read("} {"), None);
}
