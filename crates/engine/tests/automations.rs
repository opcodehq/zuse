use std::{sync::Arc, time::Duration};
use zuse_engine::{EngineCore, EngineProfile, HarnessRegistry};
use zuse_protocol::{AgentEvent, ChatConfig, DoneStatus, HarnessId, SandboxLevel, automation::*};
use zuse_providers::mock::MockHarness;
use zuse_rpc::{RpcReply, RpcService};

fn registry() -> Arc<HarnessRegistry> {
    let r = Arc::new(HarnessRegistry::new());
    r.register(Arc::new(MockHarness {
        script: vec![
            AgentEvent::SessionStarted {
                harness: HarnessId::Mock,
                model: "mock".into(),
                tools: vec![],
                cwd: "/tmp".into(),
                session_id: "mock-automation".into(),
                assistant_message_id: "assistant-automation".into(),
            },
            AgentEvent::TextDelta {
                text: "Done".into(),
            },
            AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: Some("mock-automation".into()),
            },
        ],
    }));
    r
}
fn config(project: &str) -> AutomationConfig {
    AutomationConfig {
        project_id: project.into(),
        name: "Daily review".into(),
        description: String::new(),
        enabled: true,
        triggers: vec![AutomationTrigger::Manual {}],
        action: AutomationAction::CodeScan,
        session_id: None,
        prompt: "Review the project".into(),
        agent: ChatConfig {
            plan: false,
            harness: HarnessId::Mock,
            model: None,
            reasoning: None,
            model_options: Default::default(),
            sandbox: SandboxLevel::WorkspaceWrite,
        },
        queue: Default::default(),
        rate_limit: Default::default(),
        notifications: vec![],
        cloud_machine: None,
    }
}
fn event(id: &str, request: &str) -> AutomationDispatch {
    AutomationDispatch {
        automation_id: id.into(),
        event_id: request.into(),
        source: "manual".into(),
        prompt: String::new(),
        context: Default::default(),
    }
}
async fn settled(core: &EngineCore, id: &str) -> AutomationRun {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let run = core.automations.runs(id, 1).pop().unwrap();
            if run.status.terminal() {
                return run;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("automation should settle")
}
#[tokio::test]
async fn saved_automation_runs_once_and_survives_engine_restart() {
    let dir = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble_with_profile(
        EngineProfile::local(dir.path()).unwrap(),
        registry(),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    core.workspace
        .create_space(
            "p",
            &core.device_id,
            project.path().to_str().unwrap(),
            None,
            false,
        )
        .unwrap();
    let rpc = core.rpc_service();
    let reply = rpc
        .handle(
            SAVE,
            serde_json::json!({"config":config("p"),"targetDeviceId":core.device_id}),
        )
        .await
        .unwrap();
    let RpcReply::Value(value) = reply else {
        panic!("unary automation reply")
    };
    let a: Automation = serde_json::from_value(value).unwrap();
    let RpcReply::Value(capabilities) = rpc
        .handle(CAPABILITIES, serde_json::json!({}))
        .await
        .unwrap()
    else {
        panic!("capabilities")
    };
    assert_eq!(capabilities["schedules"], true);
    drop(rpc);
    let first = core
        .automations
        .dispatch(event(&a.id, "request"))
        .await
        .unwrap();
    assert_eq!(
        core.automations
            .dispatch(event(&a.id, "request"))
            .await
            .unwrap()
            .id,
        first.id
    );
    let done = settled(&core, &a.id).await;
    assert_eq!(
        done.status,
        AutomationRunStatus::Completed,
        "{:?}",
        done.error
    );
    let chat = core.workspace.chat(&done.chat_id).unwrap().unwrap();
    let config = chat.config.unwrap();
    assert_eq!(config.sandbox, SandboxLevel::WorkspaceWrite);
    assert!(config.plan);
    let handle = core.doc_host.open_local(&done.chat_id).unwrap();
    let entries = handle.doc().read_entries().unwrap();
    assert_eq!(
        entries
            .iter()
            .filter(|e| e.role == zuse_doc::MessageRole::User)
            .count(),
        1
    );
    core.shutdown().await;
    drop(handle);
    drop(core);
    let core = EngineCore::assemble_with_profile(
        EngineProfile::local(dir.path()).unwrap(),
        registry(),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    assert_eq!(core.automations.list(Some("p")).len(), 1);
    assert_eq!(
        core.automations
            .dispatch(event(&a.id, "request"))
            .await
            .unwrap()
            .id,
        first.id
    );
    assert_eq!(core.automations.runs(&a.id, 50).len(), 1);
    core.shutdown().await;
}
#[tokio::test]
async fn revisions_host_ownership_and_disabled_definitions_are_enforced() {
    let dir = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble_with_profile(
        EngineProfile::local(dir.path()).unwrap(),
        registry(),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    core.workspace
        .create_space("p", &core.device_id, "/tmp", None, false)
        .unwrap();
    core.workspace
        .create_space("remote", "other-device", "/tmp/remote", None, false)
        .unwrap();
    assert!(
        core.automations
            .save(AutomationSave {
                id: None,
                expected_revision: None,
                config: config("remote")
            })
            .await
            .is_err()
    );
    let mut c = config("p");
    c.enabled = false;
    let a = core
        .automations
        .save(AutomationSave {
            id: None,
            expected_revision: None,
            config: c.clone(),
        })
        .await
        .unwrap();
    assert!(core.automations.dispatch(event(&a.id, "1")).await.is_err());
    assert!(
        core.automations
            .save(AutomationSave {
                id: Some(a.id.clone()),
                expected_revision: None,
                config: c.clone()
            })
            .await
            .is_err()
    );
    let updated = core
        .automations
        .save(AutomationSave {
            id: Some(a.id.clone()),
            expected_revision: Some(a.revision),
            config: c.clone(),
        })
        .await
        .unwrap();
    assert_eq!(updated.revision, 2);
    assert!(
        core.automations
            .save(AutomationSave {
                id: Some(a.id.clone()),
                expected_revision: Some(a.revision),
                config: c
            })
            .await
            .is_err()
    );
    core.automations.delete(&a.id).await.unwrap();
    assert!(core.automations.list(None).is_empty());
    core.shutdown().await;
}

#[tokio::test]
async fn queued_run_can_be_cancelled_before_a_session_is_created() {
    let dir = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble_with_profile(
        EngineProfile::local(dir.path()).unwrap(),
        registry(),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    core.workspace
        .create_space("p", &core.device_id, "/tmp", None, false)
        .unwrap();
    let a = core
        .automations
        .save(AutomationSave {
            id: None,
            expected_revision: None,
            config: config("p"),
        })
        .await
        .unwrap();
    let accepted = core
        .automations
        .dispatch(event(&a.id, "cancel"))
        .await
        .unwrap();
    assert_eq!(
        core.automations.run_automation(&accepted.id).as_deref(),
        Some(a.id.as_str())
    );
    let rpc = core.rpc_service();
    // Cancellation scoped to another automation is refused, without depending
    // on how much newer history exists.
    assert!(
        rpc.handle(
            CANCEL,
            serde_json::json!({"runId":accepted.id,"automationId":"another"}),
        )
        .await
        .is_err()
    );
    let RpcReply::Value(cancelled) = rpc
        .handle(
            CANCEL,
            serde_json::json!({"runId":accepted.id,"automationId":a.id}),
        )
        .await
        .unwrap()
    else {
        panic!("unary cancel reply")
    };
    drop(rpc);
    let cancelled: AutomationRun = serde_json::from_value(cancelled).unwrap();
    assert_eq!(cancelled.status, AutomationRunStatus::Cancelled);
    assert!(core.workspace.chat(&accepted.chat_id).unwrap().is_none());
    core.shutdown().await;
}
