use super::*;
use zuse_automations::matches_event;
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
fn rate_and_nonqueued_concurrency_have_durable_skipped_receipts() {
    let mut s = state();
    s.definitions
        .get_mut("automation")
        .unwrap()
        .config
        .queue
        .enabled = false;
    admit(&mut s, event("1"), false).unwrap();
    let skipped = admit(&mut s, event("2"), false).unwrap();
    assert_eq!(skipped.status, AutomationRunStatus::Skipped);
    assert_eq!(admit(&mut s, event("2"), false).unwrap().id, skipped.id);
    s.definitions
        .get_mut("automation")
        .unwrap()
        .config
        .queue
        .enabled = true;
    s.definitions
        .get_mut("automation")
        .unwrap()
        .config
        .rate_limit
        .count = 1;
    let skipped = admit(&mut s, event("3"), false).unwrap();
    assert!(skipped.error.unwrap().contains("Rate limit"));
}
#[test]
fn event_filters_check_bot_channel_repository_and_action() {
    let mut c = config();
    c.triggers = vec![AutomationTrigger::Github {
        events: vec!["issues".into()],
        repositories: vec!["owner/repo".into()],
        actions: vec!["opened".into()],
    }];
    let mut e = event("1");
    e.source = "github".into();
    e.context = [
        ("event".into(), "issues".into()),
        ("repository".into(), "owner/repo".into()),
        ("action".into(), "opened".into()),
    ]
    .into();
    assert!(matches_event(&c, &e));
    e.context.insert("repository".into(), "other/repo".into());
    assert!(!matches_event(&c, &e));
    c.triggers = vec![AutomationTrigger::Slack {
        events: vec!["message".into()],
        channel_ids: vec!["C123".into()],
        keywords: vec!["bug".into()],
        include_bot_messages: false,
        bot_ids: vec![],
        alerts_only: false,
    }];
    e.source = "slack".into();
    e.prompt = "BUG report".into();
    e.context = [
        ("event".into(), "message".into()),
        ("channelId".into(), "C123".into()),
    ]
    .into();
    assert!(matches_event(&c, &e));
    e.context.insert("botId".into(), "B123".into());
    assert!(!matches_event(&c, &e));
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
#[test]
fn unknown_legacy_policy_is_rejected_instead_of_ignored() {
    let mut c = serde_json::to_value(config()).unwrap();
    c["spendLimitUsd"] = serde_json::json!(1);
    assert!(serde_json::from_value::<AutomationConfig>(c).is_err());
}

#[tokio::test]
async fn interrupted_admission_reuses_the_same_durable_command() {
    use crate::{EngineCore, EngineProfile, HarnessRegistry};
    use zuse_protocol::{AgentEvent, DoneStatus};
    use zuse_providers::mock::MockHarness;
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("engine");
    let registry = Arc::new(HarnessRegistry::new());
    registry.register(Arc::new(MockHarness {
        script: vec![AgentEvent::Done {
            status: DoneStatus::Completed,
            result: Some("done".into()),
            error: None,
            session_id: None,
        }],
    }));
    let core = EngineCore::assemble_with_profile(
        EngineProfile::local(&data).unwrap(),
        registry,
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
    let service = Automations::open(
        &dir.path().join("automations"),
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
    let mut event = event("replayed");
    event.automation_id = a.id.clone();
    let accepted = service.dispatch(event).await.unwrap();
    service.tick().await.unwrap();
    // Simulate the durable admission succeeding just before the status commit
    // was lost: retain the immutable command snapshot, replay the queued state.
    service
        .inner
        .store
        .update(|state| {
            state.runs[0].view.status = AutomationRunStatus::Queued;
            Ok(())
        })
        .unwrap();
    service.tick().await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            service.tick().await.unwrap();
            if service.runs(&a.id, 1)[0].status.terminal() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(service.runs(&a.id, 10).len(), 1);
    let handle = core.doc_host.open_local(&accepted.chat_id).unwrap();
    assert_eq!(handle.doc().read_commands().unwrap().len(), 1);
    assert_eq!(
        handle
            .doc()
            .read_entries()
            .unwrap()
            .iter()
            .filter(|e| e.role == zuse_doc::MessageRole::User)
            .count(),
        1
    );
    // Cancellation must also erase an already held turn-boundary row.
    let message_id = format!("automation-message:{}", accepted.id);
    handle
        .doc()
        .push_queued(&zuse_doc::QueuedMessage {
            id: message_id.clone(),
            text: "held work".into(),
            attachments: vec![],
            hold_for_turn_end: true,
            issued_by: core.device_id.clone(),
            issued_at: crate::now_ms(),
            edited_at: None,
            delivery_gate: None,
        })
        .unwrap();
    let command_id = service.inner.store.read().runs[0]
        .command
        .as_ref()
        .unwrap()
        .id
        .clone();
    core.doc_host
        .cancel_automation_command(&accepted.chat_id, &command_id, &message_id)
        .await
        .unwrap();
    assert!(handle.doc().read_queue().unwrap().is_empty());
    core.shutdown().await;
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
async fn pending_cloud_creation_blocks_delete_and_can_be_cancelled() {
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
    let service = Automations::open(
        &dir.path().join("automation"),
        core.workspace.clone(),
        core.doc_host.clone(),
        core.sessions.clone(),
    )
    .unwrap();
    assert!(!service.capabilities()["slackTriage"].as_bool().unwrap());
    assert!(
        service
            .save(AutomationSave {
                id: None,
                expected_revision: None,
                config: config()
            })
            .await
            .unwrap_err()
            .contains("hosted")
    );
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
    let run = service.dispatch(e).await.unwrap();
    service
        .inner
        .store
        .update(|state| {
            state.runs[0].cloud_launch_pending = true;
            state.runs[0].cloud_owner = Some("owner".into());
            Ok(())
        })
        .unwrap();
    assert!(
        service
            .delete(&a.id)
            .await
            .unwrap_err()
            .contains("Cancel active")
    );
    let in_flight = service.inner.gate.lock().await;
    tokio::time::timeout(
        std::time::Duration::from_millis(100),
        service.cancel(&run.id),
    )
    .await
    .expect("Cloud cancellation must not wait for its create request")
    .unwrap();
    drop(in_flight);
    // A disconnected owner cannot abort the tick or turn uncertain creation into
    // a completed cancellation. Another run can still make progress.
    service.tick().await.unwrap();
    assert_eq!(
        service.runs(&a.id, 1)[0].status,
        AutomationRunStatus::Cancelling
    );
    core.shutdown().await;
}

#[tokio::test]
async fn hosted_profile_without_bridge_retains_due_schedules_without_executing_them() {
    use crate::{EngineCore, EngineProfile, HarnessRegistry, InstanceLock};
    let dir = tempfile::tempdir().unwrap();
    let registry = Arc::new(HarnessRegistry::new());
    let profile = EngineProfile::local(dir.path()).unwrap();
    let core = EngineCore::assemble_with_profile(profile, registry.clone(), HarnessId::Mock, None)
        .unwrap();
    core.automations.shutdown().await;
    core.workspace
        .create_space(
            "project",
            &core.device_id,
            dir.path().to_str().unwrap(),
            None,
            false,
        )
        .unwrap();
    let mut c = config();
    c.triggers = vec![AutomationTrigger::Schedule {
        cron: "* * * * *".into(),
        timezone: "UTC".into(),
        once_at: None,
    }];
    let definition = core
        .automations
        .save(AutomationSave {
            id: None,
            expected_revision: None,
            config: c.clone(),
        })
        .await
        .unwrap();
    core.automations
        .inner
        .store
        .update(|state| {
            state
                .definitions
                .get_mut(&definition.id)
                .unwrap()
                .next_run_at = Some(1);
            state.cursors.insert(definition.id.clone(), vec![Some(1)]);
            Ok(())
        })
        .unwrap();
    core.shutdown().await;
    drop(core);
    let profile = EngineProfile::local(dir.path()).unwrap();
    let lock = InstanceLock::acquire(profile.device_root()).unwrap();
    let core = EngineCore::assemble_hosted(profile, registry, HarnessId::Mock, lock, Some("root"))
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(core.automations.get(&definition.id).unwrap().config.enabled);
    assert!(core.automations.runs(&definition.id, 100).is_empty());
    let capabilities = core.automations.capabilities();
    assert_eq!(capabilities["environment"], "cloud");
    for capability in [
        "cloudWake",
        "publicWebhookIngress",
        "slackTriage",
        "schedules",
    ] {
        assert_eq!(capabilities[capability], false);
    }
    assert!(
        core.automations
            .save(AutomationSave {
                id: Some(definition.id.clone()),
                expected_revision: Some(definition.revision),
                config: c.clone()
            })
            .await
            .unwrap_err()
            .contains("not ready")
    );
    c.enabled = false;
    core.automations
        .save(AutomationSave {
            id: Some(definition.id),
            expected_revision: Some(definition.revision),
            config: c,
        })
        .await
        .unwrap();
    core.shutdown().await;
}
