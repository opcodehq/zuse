//! The computer's policy, at the two places everything passes through: a call
//! from any client, and a message on its way to an agent.
use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use zuse_doc::{SessionCommandEntry, SessionCommandPayload, SessionCommandStatus};
use zuse_engine::{EngineCore, EngineProfile, HarnessRegistry};
use zuse_policy::Policy;
use zuse_protocol::managed_policy::{
    Capability, ManagedPolicy, OWN_MCP_SERVERS_OPTION, PolicyState, Rules, WATCH,
};
use zuse_protocol::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SteeringMode,
};
use zuse_providers::{Harness, HarnessError, RunControls};
use zuse_rpc::methods;

const CHAT: &str = "governed";
/// Works until it is stopped.
const WORK: &str = "work for a long time";

#[derive(Default)]
struct Agent {
    ran: Mutex<Vec<RunRequest>>,
    stopped: Arc<AtomicBool>,
}

#[async_trait]
impl Harness for Agent {
    fn id(&self) -> HarnessId {
        HarnessId::Codex
    }
    fn display_name(&self) -> &str {
        "Agent"
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn steering_mode(&self) -> SteeringMode {
        SteeringMode::TurnBoundary
    }
    fn reasoning_levels(&self) -> &[ReasoningLevel] {
        &[]
    }
    async fn models(&self) -> Result<Vec<Model>, HarnessError> {
        let model = |id: &str| Model {
            id: id.into(),
            label: id.into(),
            description: None,
            reasoning_levels: vec![],
            options: vec![],
            unlimited: false,
        };
        Ok(vec![model("large-1"), model("small-1"), model("small-2")])
    }
    async fn run(
        &self,
        request: RunRequest,
        controls: RunControls,
    ) -> Result<BoxStream<'static, Result<AgentEvent, HarnessError>>, HarnessError> {
        let works = request.prompt.contains(WORK);
        self.ran.lock().unwrap().push(request);
        let stop = controls.interrupt.clone();
        let stopped = self.stopped.clone();
        Ok(futures::stream::once(async move {
            let status = if works {
                stop.cancelled().await;
                stopped.store(true, Ordering::SeqCst);
                DoneStatus::Interrupted
            } else {
                DoneStatus::Completed
            };
            Ok(AgentEvent::Done {
                status,
                result: None,
                error: None,
                session_id: None,
            })
        })
        .boxed())
    }
}

struct Computer {
    core: Arc<EngineCore>,
    agent: Arc<Agent>,
    policy: Policy,
    sent: AtomicUsize,
    dir: tempfile::TempDir,
}

fn rules(rules: Rules) -> ManagedPolicy {
    ManagedPolicy {
        state: PolicyState::Applied,
        source: "/etc/zuse/policy.json".into(),
        organization: Some("Example Corp".into()),
        rules,
        problems: vec![],
    }
}

fn list(ids: &[&str]) -> Option<Vec<String>> {
    Some(ids.iter().map(|id| (*id).to_owned()).collect())
}

impl Computer {
    async fn with(policy: ManagedPolicy) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let policy = Policy::fixed(policy);
        let agent = Arc::new(Agent::default());
        let registry = HarnessRegistry::new().with_policy(policy.clone());
        registry.register(agent.clone());
        let profile =
            EngineProfile::legacy_personal(dir.path(), "owner").with_durable_command_commits();
        let core = Arc::new(
            EngineCore::assemble_with_profile(profile, Arc::new(registry), HarnessId::Codex, None)
                .unwrap(),
        );
        let computer = Self {
            core,
            agent,
            policy,
            sent: Default::default(),
            dir,
        };
        computer
            .call(
                methods::MUTATE,
                json!({
                    "op": "createChat", "chatId": CHAT, "deviceId": computer.core.device_id,
                    "cwd": computer.dir.path(), "config": {"harness": "codex", "model": "large-1", "sandbox": "workspace-write"},
                }),
            )
            .await
            .unwrap();
        // Pre-titled, so the titler never sends the agent a prompt of its own.
        computer
            .core
            .workspace
            .rename_chat(CHAT, "Pre-titled")
            .unwrap();
        computer
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        zuse_rpc::memory_client(self.core.rpc_service())
            .call(method, params)
            .await
            .map_err(|error| error.to_string())
    }

    /// Send a message that asks for everything an agent can have.
    async fn send(&self, prompt: &str, model: Option<&str>) {
        let id = self.sent.fetch_add(1, Ordering::SeqCst);
        let entry = SessionCommandEntry {
            id: format!("run-{id}"),
            payload: SessionCommandPayload::Run {
                message_id: format!("message-{id}"),
                request: RunRequest {
                    plan: false,
                    mcp: None,
                    prompt: prompt.into(),
                    harness: Some(HarnessId::Codex),
                    model: model.map(Into::into),
                    reasoning: None,
                    model_options: Default::default(),
                    cwd: self.dir.path().to_string_lossy().into_owned(),
                    sandbox: SandboxLevel::DangerFullAccess,
                    auto_approve: true,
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
        runtime.drain(CHAT).await.unwrap();
    }

    fn ran(&self) -> Vec<RunRequest> {
        self.agent.ran.lock().unwrap().clone()
    }

    fn stopped(&self) -> bool {
        self.agent.stopped.load(Ordering::SeqCst)
    }

    fn transcript(&self) -> String {
        let chat = self.core.doc_host.open(CHAT).unwrap();
        format!("{:?}", chat.writer().read_entries().unwrap())
    }

    async fn until(&self, what: &str, holds: impl Fn(&Self) -> bool) {
        tokio::time::timeout(Duration::from_secs(10), async {
            while !holds(self) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{what}: {}", self.transcript()));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_runs_with_no_more_than_the_policy_allows() {
    let computer = Computer::with(rules(Rules {
        allowed_agents: list(&["codex"]),
        allowed_models: list(&["small-*"]),
        max_access: Some(SandboxLevel::Auto),
        blocked: vec![Capability::PluginsAndMcp],
    }))
    .await;
    computer.send("hello", None).await;
    computer.until("it ran", |c| !c.ran().is_empty()).await;
    let ran = &computer.ran()[0];
    // The agent's own choice would have been `large-1`.
    assert_eq!(ran.model.as_deref(), Some("small-1"));
    assert_eq!(ran.sandbox, SandboxLevel::Auto);
    assert!(!ran.auto_approve);
    assert_eq!(
        ran.model_options.get(OWN_MCP_SERVERS_OPTION),
        Some(&false.into())
    );
    computer.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_forbidden_model_or_agent_never_runs_and_the_chat_says_why() {
    let computer = Computer::with(rules(Rules {
        allowed_models: list(&["small-*"]),
        ..Rules::default()
    }))
    .await;
    computer.send("hello", Some("large-1")).await;
    let why = "Example Corp doesn’t allow the model “large-1”";
    computer
        .until("the model is refused", |c| c.transcript().contains(why))
        .await;

    computer.policy.replace(rules(Rules {
        allowed_agents: list(&["claude-code"]),
        ..Rules::default()
    }));
    computer.send("hello again", Some("small-1")).await;
    let why = "Example Corp doesn’t allow the agent “codex”";
    computer
        .until("the agent is refused", |c| c.transcript().contains(why))
        .await;
    assert!(computer.ran().is_empty(), "{:?}", computer.ran());
    computer.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_changed_policy_stops_only_the_runs_it_forbids() {
    let computer = Computer::with(ManagedPolicy::default()).await;
    computer.send(WORK, Some("large-1")).await;
    computer.until("it runs", |c| !c.ran().is_empty()).await;

    // Nothing this run needs.
    computer.policy.replace(rules(Rules {
        allowed_models: list(&["large-*"]),
        blocked: vec![Capability::Sharing],
        ..Rules::default()
    }));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!computer.stopped());
    assert!(!computer.transcript().contains("Example Corp"));

    computer.policy.replace(rules(Rules {
        max_access: Some(SandboxLevel::WorkspaceWrite),
        ..Rules::default()
    }));
    computer
        .until("it is stopped", |c| {
            c.stopped()
                && c.transcript()
                    .contains("Example Corp doesn’t allow this access level")
        })
        .await;

    // The next message runs, with what is allowed now.
    computer.send("go on", Some("large-1")).await;
    computer.until("the next ran", |c| c.ran().len() == 2).await;
    assert_eq!(computer.ran()[1].sandbox, SandboxLevel::WorkspaceWrite);
    computer.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_forbidden_call_is_refused_and_turning_things_off_still_works() {
    let computer = Computer::with(rules(Rules::strictest())).await;
    for (method, params) in [
        (
            methods::START_DIRECT_ACCESS,
            json!({"listen": "127.0.0.1:0"}),
        ),
        (
            methods::START_BROWSER_ACCESS,
            json!({"listen": "0.0.0.0:0", "assets": "/"}),
        ),
        (
            methods::PLUGINS,
            json!({"action": "addServer", "name": "docs", "url": "https://mcp.example.com"}),
        ),
    ] {
        let refused = computer.call(method, params).await.unwrap_err();
        assert!(refused.contains("Example Corp doesn’t allow"), "{refused}");
    }
    // Past the policy, and on to what signing in is for.
    let listed = computer.call(methods::PLUGINS, json!({"action": "list"}));
    assert!(listed.await.unwrap_err().starts_with("Sign in"));
    computer
        .call(methods::STOP_BROWSER_ACCESS, json!({}))
        .await
        .unwrap();
    computer.core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn clients_see_the_policy_and_each_change_of_it() {
    let computer = Computer::with(rules(Rules::default())).await;
    let client = zuse_rpc::memory_client(computer.core.rpc_service());
    let mut seen = client.subscribe(WATCH, json!({})).await.unwrap();
    let mut next = async || -> ManagedPolicy {
        let item = tokio::time::timeout(Duration::from_secs(10), seen.recv())
            .await
            .expect("an update")
            .expect("the stream goes on");
        serde_json::from_value(item).unwrap()
    };
    assert_eq!(next().await, rules(Rules::default()));
    let changed = rules(Rules {
        blocked: vec![Capability::Sharing],
        ..Rules::default()
    });
    computer.policy.replace(changed.clone());
    assert_eq!(next().await, changed);
    computer.core.shutdown().await;
}
