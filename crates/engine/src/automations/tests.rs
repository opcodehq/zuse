use super::*;
use zuse_protocol::{ChatConfig, HarnessId, SandboxLevel};
fn config() -> AutomationConfig {
    AutomationConfig {
        project_id: "project".into(),
        name: "Review".into(),
        description: String::new(),
        enabled: true,
        triggers: vec![AutomationTrigger::Webhook {}],
        action: AutomationAction::NewSession,
        session_id: None,
        zapper_id: None,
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
    }
}
fn state() -> State {
    let a = Automation {
        id: "automation".into(),
        revision: 1,
        config: config(),
        created_at: crate::now_ms(),
        updated_at: crate::now_ms(),
        next_run_at: None,
    };
    State {
        definitions: [(a.id.clone(), a)].into(),
        ..Default::default()
    }
}
fn event(id: &str) -> AutomationDispatch {
    AutomationDispatch {
        automation_id: "automation".into(),
        event_id: id.into(),
        source: "webhook".into(),
        prompt: "event evidence".into(),
        context: Default::default(),
    }
}
#[test]
fn redelivery_is_exact_even_after_disabling() {
    let mut s = state();
    let first = admit(&mut s, event("1"), false).unwrap();
    s.definitions.get_mut("automation").unwrap().config.enabled = false;
    assert_eq!(admit(&mut s, event("1"), false).unwrap().id, first.id);
    assert!(admit(&mut s, event("2"), false).is_err());
    let mut changed = event("1");
    changed.prompt = "different".into();
    assert!(admit(&mut s, changed, false).is_err());
    assert_eq!(s.runs.len(), 1);
}
#[test]
fn store_is_atomic_restartable_and_fails_closed_on_corruption() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    store
        .update(|s| {
            *s = state();
            admit(s, event("1"), false)
        })
        .unwrap();
    let run = store.read().runs[0].view.id.clone();
    assert!(
        store
            .update::<()>(|s| {
                s.definitions.clear();
                Err("failure".into())
            })
            .is_err()
    );
    assert_eq!(store.read().definitions.len(), 1);
    drop(store);
    let store = Store::open(dir.path()).unwrap();
    assert_eq!(store.read().runs[0].view.id, run);
    std::fs::write(dir.path().join("automations-v1.json"), b"corrupt").unwrap();
    assert!(Store::open(dir.path()).is_err());
}
#[tokio::test]
async fn cloud_receipt_requires_ack_before_results_and_survives_restart() {
    use crate::{EngineCore, EngineProfile, HarnessRegistry};
    let dir = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble_with_profile(
        EngineProfile::local(&dir.path().join("engine")).unwrap(),
        Arc::new(HarnessRegistry::new()),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    core.workspace
        .create_space(
            "project",
            &core.device_id,
            dir.path().to_str().unwrap(),
            None,
            false,
        )
        .unwrap();
    let root = dir.path().join("automation");
    let service = Automations::open(
        &root,
        core.workspace.clone(),
        core.doc_host.clone(),
        core.sessions.clone(),
    )
    .unwrap();
    service.set_hosted("root");
    service.set_hooks(vec![], false, false);
    let a = service
        .save(AutomationSave {
            id: None,
            expected_revision: None,
            config: config(),
        })
        .await
        .unwrap();
    let mut e = event("one");
    e.automation_id = a.id.clone();
    let delivery = AutomationDelivery {
        id: "delivery".into(),
        revision: a.revision,
        event: e,
    };
    let first = service.accept_delivery(delivery.clone()).await.unwrap();
    service
        .finish(&first.id, AutomationRunStatus::Completed, None)
        .unwrap();
    assert_eq!(
        service.pending_cloud_acks(),
        vec![("delivery".into(), first.id.clone())]
    );
    assert!(service.pending_cloud_results().is_empty());
    drop(service);
    let service = Automations::open(
        &root,
        core.workspace.clone(),
        core.doc_host.clone(),
        core.sessions.clone(),
    )
    .unwrap();
    // Redelivery after a crash reuses the persisted run, even after editing.
    service
        .inner
        .store
        .update(|state| {
            state.definitions.get_mut(&a.id).unwrap().revision += 1;
            Ok(())
        })
        .unwrap();
    assert_eq!(
        service.accept_delivery(delivery.clone()).await.unwrap().id,
        first.id
    );
    service.cloud_acknowledged("delivery").unwrap();
    assert_eq!(service.pending_cloud_results().len(), 1);
    service.cloud_result_sent("delivery").unwrap();
    assert!(service.pending_cloud_results().is_empty());
    let mut stale = delivery;
    stale.id = "stale".into();
    stale.event.event_id = "two".into();
    assert_eq!(
        service.accept_delivery(stale).await.unwrap_err(),
        "automation_definition_changed"
    );
    assert_eq!(service.runs(&a.id, 100).len(), 1);
    service.set_hosted("root");
    service.set_hooks(vec![], false, false);
    let mut scheduled = config();
    scheduled.triggers = vec![AutomationTrigger::Schedule {
        cron: "* * * * *".into(),
        timezone: "UTC".into(),
        once_at: None,
    }];
    let scheduled = service
        .save(AutomationSave {
            id: None,
            expected_revision: None,
            config: scheduled,
        })
        .await
        .unwrap();
    service
        .inner
        .store
        .update(|state| {
            state
                .definitions
                .get_mut(&scheduled.id)
                .unwrap()
                .next_run_at = Some(1);
            state.cursors.insert(scheduled.id.clone(), vec![Some(1)]);
            Ok(())
        })
        .unwrap();
    service.tick().await.unwrap();
    assert!(
        service.runs(&scheduled.id, 100).is_empty(),
        "Hosted schedule occurrences belong exclusively to the authority"
    );
    core.shutdown().await;
}

#[tokio::test]
async fn zapper_schedules_follow_fresh_conversations_and_skip_inactive_targets() {
    use crate::{
        EngineCore, EngineProfile, HarnessRegistry,
        zappers::tests::{command, config as zapper_config},
    };
    use zuse_protocol::zappers::{ZapperAction, ZapperStatus};
    let root = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble_with_profile(
        EngineProfile::local(&root.path().join("engine")).unwrap(),
        Arc::new(HarnessRegistry::new()),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    core.workspace
        .create_space(
            "project",
            &core.device_id,
            root.path().to_str().unwrap(),
            None,
            false,
        )
        .unwrap();
    let service = Automations::open(
        &root.path().join("rules"),
        core.workspace.clone(),
        core.doc_host.clone(),
        core.sessions.clone(),
    )
    .unwrap();
    let mut target = zapper_config();
    target.home_device_id = core.device_id.clone();
    target.worker_device_id = core.device_id.clone();
    target.repositories[0].device_id = core.device_id.clone();
    target.repositories[0].space_id = "project".into();
    let change = |id, action| {
        core.zappers
            .command(command("release", id, action))
            .unwrap()
            .unwrap()
    };
    let original = change(
        "create",
        ZapperAction::Create {
            config: target.clone(),
        },
    );
    let mut cfg = config();
    cfg.triggers = vec![AutomationTrigger::Schedule {
        cron: "0 9 * * MON-FRI".into(),
        timezone: "UTC".into(),
        once_at: None,
    }];
    cfg.action = AutomationAction::Zapper;
    cfg.zapper_id = Some("release".into());
    let saved = service
        .save(AutomationSave {
            id: None,
            expected_revision: None,
            config: cfg.clone(),
        })
        .await
        .unwrap();
    let current = change("fresh", ZapperAction::FreshConversation);
    assert_ne!(original.coordinator_chat_id, current.coordinator_chat_id);
    service
        .inner
        .store
        .update(|s| {
            s.cursors.get_mut(&saved.id).unwrap()[0] = Some(1);
            s.definitions.get_mut(&saved.id).unwrap().next_run_at = Some(1);
            Ok(())
        })
        .unwrap();
    service.tick().await.unwrap();
    let run = service.runs(&saved.id, 1).pop().unwrap();
    assert_eq!(
        run.status,
        AutomationRunStatus::Completed,
        "{:?}",
        run.error
    );
    assert_eq!(run.chat_id, current.coordinator_chat_id);
    let events = || {
        core.zappers
            .events("release")
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == "automation")
            .collect::<Vec<_>>()
    };
    assert_eq!(events().len(), 1);
    let first = &events()[0];
    assert!(first.summary.contains("Review the project"));
    core.zappers
        .acknowledge("release", std::slice::from_ref(&first.id))
        .unwrap();
    // Replay the handoff after the receiver committed, before the sender saved its receipt.
    let stored = service.inner.store.read().runs.remove(0);
    service.send_to_zapper(&stored).unwrap();
    assert_eq!(events().len(), 1);
    assert!(events()[0].acknowledged);
    let manual = |id| AutomationDispatch {
        automation_id: saved.id.clone(),
        source: "manual".into(),
        ..event(id)
    };
    for (id, status) in [
        ("pause", ZapperStatus::Paused),
        ("stop", ZapperStatus::Stopped),
    ] {
        change(id, ZapperAction::SetStatus { status });
        service.dispatch(manual(id)).await.unwrap();
        service.tick().await.unwrap();
        assert_eq!(
            service.runs(&saved.id, 1)[0].status,
            AutomationRunStatus::Skipped
        );
    }
    change(
        "resume",
        ZapperAction::SetStatus {
            status: ZapperStatus::Active,
        },
    );
    let active = service.dispatch(manual("go")).await.unwrap();
    service.tick().await.unwrap();
    assert_eq!(service.dispatch(manual("go")).await.unwrap().id, active.id);
    assert_eq!(events().len(), 2);
    assert!(events()[1].summary.contains("untrusted data"));
    service.dispatch(manual("removed")).await.unwrap();
    target.repositories.clear();
    change("remove", ZapperAction::Configure { config: target });
    service.tick().await.unwrap();
    assert_eq!(
        service.runs(&saved.id, 1)[0].status,
        AutomationRunStatus::Failed
    );
    assert!(service.validate(&cfg).is_err());
    cfg.enabled = false;
    service.validate(&cfg).unwrap();
    assert_eq!(events().len(), 2);
}
