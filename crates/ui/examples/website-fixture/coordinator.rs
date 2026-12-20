use super::Merchant;
use futures::{
    StreamExt,
    stream::{self, BoxStream},
};
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::Notify;
use zuse_engine::{EngineCore, HarnessRegistry};
use zuse_mcp::{Origin, Tools, Zuse};
use zuse_protocol::{
    AgentEvent, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
    SteeringMode,
    interns::{Intern, InternAction, InternCommand, InternConfig, InternModel, InternStatus},
};
use zuse_providers::{Harness, HarnessError, RunControls};

struct GardenShop(Arc<Notify>);

#[async_trait::async_trait]
impl Harness for GardenShop {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Garden shop"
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
        let started = self.0.clone();
        let session_id = uuid::Uuid::new_v4().to_string();
        let session = AgentEvent::SessionStarted {
            harness: HarnessId::Mock,
            model: "garden".into(),
            tools: vec![],
            cwd: request.cwd,
            session_id: session_id.clone(),
            assistant_message_id: uuid::Uuid::new_v4().to_string(),
        };
        Ok(stream::iter([Ok(session)])
            .chain(stream::once(async move {
                started.notify_one();
                controls.interrupt.cancelled().await;
                Ok(AgentEvent::Done {
                    status: DoneStatus::Interrupted,
                    result: None,
                    error: None,
                    session_id: Some(session_id),
                })
            }))
            .boxed())
    }
}

pub struct Coordinator {
    pub tools: Arc<Tools>,
    intern_id: String,
    merchant: Merchant,
    started: Arc<Notify>,
    cwd: String,
}

pub async fn start(
    data: PathBuf,
    merchant: Merchant,
) -> anyhow::Result<(Arc<EngineCore>, Intern, Arc<Coordinator>)> {
    let registry = HarnessRegistry::new();
    let started = Arc::new(Notify::new());
    registry.register(Arc::new(GardenShop(started.clone())));
    let core = Arc::new(EngineCore::assemble(
        &data,
        Arc::new(registry),
        HarnessId::Mock,
        None,
    )?);
    let intern = create_shop(&core, "orchard")?;
    let chat = &intern.coordinator_chat_id;
    let coordinator = Arc::new(Coordinator {
        intern_id: intern.id.clone(),
        tools: Arc::new(client(&core, chat, &merchant, true)),
        merchant: merchant.clone(),
        started,
        cwd: data.to_string_lossy().into_owned(),
    });
    let worker = client(&core, chat, &merchant, false);
    assert!(coordinator.tools.has("intern_website"));
    assert!(!worker.has("intern_website"));
    coordinator.dispatch(&core, chat).await?;
    let args = super::Scenario::args("shop.test", merchant.port(), "checkout");
    let requests = merchant.request_count();
    assert_eq!(
        worker
            .call("intern_website", args.clone())
            .await
            .unwrap_err(),
        "Private forms require an Intern coordinator"
    );
    assert_eq!(merchant.request_count(), requests);
    let mut swapped = args;
    swapped["internId"] = "another".into();
    coordinator.assert_denied(swapped).await;
    Ok((core, intern, coordinator))
}

impl Coordinator {
    pub async fn other_shop(&self, core: &EngineCore) -> anyhow::Result<(Intern, Arc<Tools>)> {
        let intern = create_shop(core, "nursery")?;
        let chat = &intern.coordinator_chat_id;
        let other = Self {
            tools: Arc::new(client(core, chat, &self.merchant, true)),
            intern_id: intern.id.clone(),
            merchant: self.merchant.clone(),
            started: self.started.clone(),
            cwd: self.cwd.clone(),
        };
        other.dispatch(core, chat).await?;
        Ok((intern, other.tools))
    }

    async fn assert_denied(&self, args: serde_json::Value) {
        let requests = self.merchant.request_count();
        let error = self.tools.call("intern_website", args).await.unwrap_err();
        assert_eq!(error, "ControlCall: capability error: control.unauthorized");
        assert_eq!(self.merchant.request_count(), requests);
    }

    pub async fn dispatch(&self, core: &EngineCore, chat: &str) -> anyhow::Result<()> {
        let mut sessions = core.sessions.watch_sessions();
        drop(
            tokio::time::timeout(
                Duration::from_secs(20),
                sessions.wait_for(|rows| {
                    rows.iter().all(|row| {
                        row.chat_id != chat || row.status == zuse_protocol::SessionStatus::Idle
                    })
                }),
            )
            .await??,
        );
        assert!(!core.sessions.has_run(chat));
        let mut args = super::Scenario::args("shop.test", self.merchant.port(), "checkout");
        args["internId"] = self.intern_id.clone().into();
        self.assert_denied(args).await;
        let message = uuid::Uuid::new_v4().to_string();
        core.sessions
            .dispatch(
                chat,
                HarnessId::Mock,
                RunRequest {
                    plan: false,
                    mcp: None,
                    prompt: "Prepare garden supplies".into(),
                    harness: None,
                    model: None,
                    reasoning: None,
                    model_options: Default::default(),
                    cwd: self.cwd.clone(),
                    sandbox: SandboxLevel::WorkspaceWrite,
                    auto_approve: false,
                    attachments: Vec::new(),
                    worktree: None,
                    resume: None,
                },
                Some(message),
            )
            .await?;
        tokio::time::timeout(Duration::from_secs(20), self.started.notified()).await?;
        assert!(core.chat_runtime.turn_in_flight(chat));
        Ok(())
    }
}

pub fn client(core: &EngineCore, chat: &str, merchant: &Merchant, coordinator: bool) -> Tools {
    let mut service = core.rpc_service();
    Arc::get_mut(&mut service)
        .unwrap()
        .set_website_connector(Arc::new(merchant.clone()));
    let origin = Origin {
        chat_id: Some(chat.to_owned()),
        device_id: Some(core.device_id.clone()),
    };
    Tools::new(Arc::new(
        Zuse::with_client(zuse_rpc::memory_client(service), origin)
            .with_control_context(Some(core.interns.grant(chat)), coordinator)
            .with_worker_context(!coordinator),
    ))
}

fn create_shop(core: &EngineCore, id: &str) -> anyhow::Result<Intern> {
    let intern = core
        .interns
        .command(InternCommand {
            command_id: format!("create-{id}"),
            intern_id: id.into(),
            expected_revision: None,
            action: InternAction::Create {
                config: InternConfig {
                    name: "Garden shop".into(),
                    purpose: "Prepare my garden supply order".into(),
                    home_device_id: core.device_id.clone(),
                    repositories: vec![],
                    coordinator_model: InternModel {
                        harness: "mock".into(),
                        model: None,
                        model_options: None,
                    },
                    worker_device_id: core.device_id.clone(),
                    max_concurrent_workers: 1,
                    max_followups: 0,
                    avatar: None,
                    weekly_review: false,
                    auto_memory: true,
                    collaborators: vec![],
                    avatar_image: None,
                },
            },
        })?
        .unwrap();
    open_conversation(core, intern)
}

pub fn pause_and_resume(core: &EngineCore, phase: &str) {
    for status in [InternStatus::Paused, InternStatus::Active] {
        let updated = core
            .interns
            .command(InternCommand {
                command_id: format!("{phase}-{status:?}"),
                intern_id: "orchard".into(),
                expected_revision: None,
                action: InternAction::SetStatus { status },
            })
            .unwrap()
            .unwrap();
        assert_eq!(updated.status, status);
        assert_eq!(core.interns.get("orchard").unwrap().status, status);
    }
}

pub fn fresh_conversation(core: &EngineCore) -> anyhow::Result<Intern> {
    let intern = core
        .interns
        .command(InternCommand {
            command_id: "fresh-orchard".into(),
            intern_id: "orchard".into(),
            expected_revision: None,
            action: InternAction::FreshConversation,
        })?
        .unwrap();
    open_conversation(core, intern)
}

fn open_conversation(core: &EngineCore, intern: Intern) -> anyhow::Result<Intern> {
    let chat = &intern.coordinator_chat_id;
    if !core
        .workspace
        .read_chats()?
        .iter()
        .any(|row| row.id == *chat)
    {
        core.workspace
            .create_chat(chat, None, Some(&core.device_id), None, None)?;
    }
    let _document = core.doc_host.open(chat)?;
    Ok(intern)
}
