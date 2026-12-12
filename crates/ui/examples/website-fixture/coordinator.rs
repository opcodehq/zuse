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
    zappers::{Zapper, ZapperAction, ZapperCommand, ZapperConfig, ZapperModel},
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
        let session = AgentEvent::SessionStarted {
            harness: HarnessId::Mock,
            model: "garden".into(),
            tools: vec![],
            cwd: request.cwd,
            session_id: "orchard".into(),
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
                    session_id: Some("orchard".into()),
                })
            }))
            .boxed())
    }
}

pub struct Coordinator {
    pub tools: Arc<Tools>,
    started: Arc<Notify>,
    cwd: String,
}

pub async fn start(
    data: PathBuf,
    merchant: Merchant,
) -> anyhow::Result<(Arc<EngineCore>, Zapper, Arc<Coordinator>)> {
    let registry = HarnessRegistry::new();
    let started = Arc::new(Notify::new());
    registry.register(Arc::new(GardenShop(started.clone())));
    let core = Arc::new(EngineCore::assemble(
        &data,
        Arc::new(registry),
        HarnessId::Mock,
        None,
    )?);
    let zapper = core
        .zappers
        .command(ZapperCommand {
            command_id: "create-orchard".into(),
            zapper_id: "orchard".into(),
            expected_revision: None,
            action: ZapperAction::Create {
                config: ZapperConfig {
                    name: "Garden shop".into(),
                    purpose: "Prepare my garden supply order".into(),
                    home_device_id: core.device_id.clone(),
                    repositories: vec![],
                    coordinator_model: ZapperModel {
                        harness: "mock".into(),
                        model: None,
                        model_options: None,
                    },
                    worker_device_id: core.device_id.clone(),
                    max_concurrent_workers: 1,
                    max_followups: 0,
                    avatar: None,
                    avatar_image: None,
                },
            },
        })?
        .unwrap();
    let chat = &zapper.coordinator_chat_id;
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
    let coordinator = Arc::new(Coordinator {
        tools: Arc::new(client(&core, chat, &merchant, true)),
        started,
        cwd: data.to_string_lossy().into_owned(),
    });
    let worker = client(&core, chat, &merchant, false);
    assert!(coordinator.tools.has("zapper_website"));
    assert!(!worker.has("zapper_website"));
    coordinator.dispatch(&core, chat).await?;
    let args = checkout();
    assert!(worker.call("zapper_website", args.clone()).await.is_err());
    let mut swapped = args;
    swapped["zapperId"] = "another".into();
    assert!(
        coordinator
            .tools
            .call("zapper_website", swapped)
            .await
            .is_err()
    );
    Ok((core, zapper, coordinator))
}

fn checkout() -> serde_json::Value {
    serde_json::json!({"zapperId":"orchard","purpose":"Prepare my order",
        "url":"https://shop.test/checkout","kind":"checkout"})
}

impl Coordinator {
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
        assert!(self.tools.call("zapper_website", checkout()).await.is_err());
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
            .with_control_context(Some(core.zappers.grant(chat)), coordinator)
            .with_worker_context(!coordinator),
    ))
}
