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
        intern_id: None,
        worktree: false,
        reuse_session: false,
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
        only_when_new: false,
        spend_limit: None,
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
async fn reused_session_continues_in_the_first_runs_chat() {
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
    let mut reuse = config("p");
    reuse.action = AutomationAction::NewSession;
    reuse.reuse_session = true;
    let a = core
        .automations
        .save(AutomationSave {
            id: None,
            expected_revision: None,
            config: reuse.clone(),
        })
        .await
        .unwrap();

    core.automations
        .dispatch(event(&a.id, "one"))
        .await
        .unwrap();
    let first = settled(&core, &a.id).await;
    assert_eq!(
        first.status,
        AutomationRunStatus::Completed,
        "{:?}",
        first.error
    );
    core.automations
        .dispatch(event(&a.id, "two"))
        .await
        .unwrap();
    let second = settled(&core, &a.id).await;
    assert_eq!(
        second.status,
        AutomationRunStatus::Completed,
        "{:?}",
        second.error
    );
    assert_ne!(first.id, second.id);
    assert_eq!(
        first.chat_id, second.chat_id,
        "later runs continue in one chat"
    );

    // An archived chat is replaced, and later runs follow the replacement.
    core.workspace
        .set_chat_archived(&first.chat_id, true)
        .unwrap();
    core.automations
        .dispatch(event(&a.id, "three"))
        .await
        .unwrap();
    let third = settled(&core, &a.id).await;
    assert_eq!(
        third.status,
        AutomationRunStatus::Completed,
        "{:?}",
        third.error
    );
    assert_ne!(third.chat_id, first.chat_id);
    core.automations
        .dispatch(event(&a.id, "four"))
        .await
        .unwrap();
    assert_eq!(settled(&core, &a.id).await.chat_id, third.chat_id);

    // Turning it off starts a new chat for every run again.
    let mut fresh = reuse;
    fresh.reuse_session = false;
    let a = core
        .automations
        .save(AutomationSave {
            id: Some(a.id),
            expected_revision: Some(a.revision),
            config: fresh,
        })
        .await
        .unwrap();
    core.automations
        .dispatch(event(&a.id, "five"))
        .await
        .unwrap();
    assert_ne!(settled(&core, &a.id).await.chat_id, third.chat_id);

    // Continuing in one chat only applies to new-session runs, one at a time.
    let mut invalid = config("p");
    invalid.reuse_session = true;
    assert!(zuse_automations::validate_config(&invalid).is_err());
    invalid.action = AutomationAction::NewSession;
    invalid.queue.max_concurrency = 2;
    assert!(zuse_automations::validate_config(&invalid).is_err());
}
