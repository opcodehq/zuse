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
