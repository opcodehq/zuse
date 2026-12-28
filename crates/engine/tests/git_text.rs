//! `WriteGitText` through the canonical RPC: real Git, a scripted agent.
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use futures::StreamExt;
use futures::stream::BoxStream;
use serde_json::{Value, json};
use zuse_engine::{EngineCore, HarnessRegistry};
use zuse_protocol::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SteeringMode,
};
use zuse_providers::{CancellationToken, Harness, HarnessError, RunControls};
use zuse_rpc::{RpcClient, methods};

/// Answers with `reply`, or never when there is none.
struct Agent {
    reply: Option<&'static str>,
    prompts: Mutex<Vec<String>>,
    interrupt: Mutex<Option<CancellationToken>>,
}

#[async_trait::async_trait]
impl Harness for Agent {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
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
        Ok(Vec::new())
    }
    async fn run(
        &self,
        _request: RunRequest,
        _controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        panic!("Git text must not be written by a run that has tools");
    }
    async fn run_isolated(
        &self,
        request: RunRequest,
        controls: RunControls,
        _instructions: &'static str,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        self.prompts.lock().unwrap().push(request.prompt);
        *self.interrupt.lock().unwrap() = Some(controls.interrupt);
        let Some(reply) = self.reply else {
            return Ok(futures::stream::pending().boxed());
        };
        let events = [
            AgentEvent::TextDelta { text: reply.into() },
            AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: None,
            },
        ];
        Ok(futures::stream::iter(events.map(Ok)).boxed())
    }
}

fn git(root: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}");
    String::from_utf8(out.stdout).unwrap().trim().into()
}

struct Fixture {
    _root: tempfile::TempDir,
    repo: PathBuf,
    _core: EngineCore,
    client: RpcClient,
    agent: Arc<Agent>,
}

impl Fixture {
    async fn new(reply: Option<&'static str>) -> Self {
        let root = tempfile::tempdir().unwrap();
        let repo = root.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        for (key, value) in [
            ("commit.gpgsign", "false"),
            ("user.name", "Fixture"),
            ("user.email", "fixture@localhost"),
        ] {
            git(&repo, &["config", key, value]);
        }
        let agent = Arc::new(Agent {
            reply,
            prompts: Mutex::default(),
            interrupt: Mutex::default(),
        });
        let registry = HarnessRegistry::new();
        registry.register(agent.clone());
        let core = EngineCore::assemble(
            &root.path().join("profile"),
            Arc::new(registry),
            HarnessId::Mock,
            None,
        )
        .unwrap();
        let client = zuse_rpc::memory_client(core.rpc_service());
        for change in [
            json!({"op": "createSpace", "spaceId": "space", "deviceId": core.device_id, "path": repo, "name": "Fixture", "gitDetected": true}),
            json!({"op": "createChat", "chatId": "chat", "spaceId": "space", "cwd": repo}),
        ] {
            client.call(methods::MUTATE, change).await.unwrap();
        }
        Self {
            _root: root,
            repo,
            _core: core,
            client,
            agent,
        }
    }

    fn stage(&self, path: &str, text: &str) {
        std::fs::write(self.repo.join(path), text).unwrap();
        git(&self.repo, &["add", "-A"]);
    }

    fn request(&self, text: Value) -> Value {
        json!({"chatId": "chat", "cwd": self.repo, "text": text})
    }

    async fn write(&self, text: Value) -> Result<Value, String> {
        self.client
            .call(methods::WRITE_GIT_TEXT, self.request(text))
            .await
            .map_err(|error| error.to_string())
    }
}

#[tokio::test]
async fn a_commit_message_comes_back_and_nothing_is_committed() {
    let f = Fixture::new(Some(
        "Sure:\n```json\n{\"title\": \"Add a\\n\", \"body\": \"Because.\"}\n```",
    ))
    .await;
    f.stage("a.rs", "fn a() {}\n");
    let saved = f
        .client
        .call(
            methods::SET_TITLE_SETTINGS,
            json!({"harness": null, "model": null, "gitInstructions": " Be brief. "}),
        )
        .await
        .unwrap();
    assert_eq!(saved["gitInstructions"], "Be brief.");
    // An older client that doesn't know the field leaves it alone.
    f.client
        .call(
            methods::SET_TITLE_SETTINGS,
            json!({"harness": null, "model": null}),
        )
        .await
        .unwrap();

    let before = git(&f.repo, &["status", "--porcelain"]);
    let text = f.write(json!({"kind": "commitMessage"})).await.unwrap();
    assert_eq!(text, json!({"title": "Add a", "body": "Because."}));
    assert_eq!(git(&f.repo, &["status", "--porcelain"]), before);
    let prompts = f.agent.prompts.lock().unwrap();
    assert!(prompts[0].contains("fn a() {}") && prompts[0].contains("Be brief."));
}

#[tokio::test]
async fn failures_say_what_to_do_and_never_ask_the_model_for_nothing() {
    let f = Fixture::new(Some("Limit reached")).await;
    let error = f.write(json!({"kind": "commitMessage"})).await.unwrap_err();
    assert!(error.contains("Stage changes"), "{error}");
    assert!(f.agent.prompts.lock().unwrap().is_empty());

    f.stage("a.rs", "fn a() {}\n");
    let error = f.write(json!({"kind": "commitMessage"})).await.unwrap_err();
    assert!(error.contains("usable text"), "{error}");

    let elsewhere =
        json!({"chatId": "chat", "cwd": std::env::temp_dir(), "text": {"kind": "commitMessage"}});
    assert!(
        f.client
            .call(methods::WRITE_GIT_TEXT, elsewhere)
            .await
            .is_err()
    );
    assert_eq!(f.agent.prompts.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn cancelling_the_request_stops_the_agent() {
    let f = Fixture::new(None).await;
    f.stage("a.rs", "fn a() {}\n");
    let request = f.request(json!({"kind": "commitMessage"}));
    let call = f.client.call_scoped(methods::WRITE_GIT_TEXT, request);
    let running = async {
        while f.agent.interrupt.lock().unwrap().is_none() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    };
    tokio::select! {
        _ = call => panic!("the agent never answers"),
        _ = running => {}
    }
    let interrupt = f.agent.interrupt.lock().unwrap().clone().unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), interrupt.cancelled())
        .await
        .expect("the agent keeps running after its caller left");
}
