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
        needs_approval: false,
        paused_reason: None,
        problem: None,
        problem_account: None,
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
/// An Intern's automation saved by an engine before the rename (v0.28.6:
/// `"action":"zapper"`, `zapperId`, a `zapper:` scope) opens and runs as an
/// Intern's, and is saved back under those names so an older engine (and
/// older hosts that refuse unknown fields) still read it.
#[test]
fn pre_rename_intern_automations_load_and_save_under_their_old_names() {
    let dir = tempfile::tempdir().unwrap();
    let mut saved = serde_json::to_value(state()).unwrap();
    let config = &mut saved["definitions"]["automation"]["config"];
    config["action"] = "zapper".into();
    config["zapperId"] = "release".into();
    config["projectId"] = "zapper:release".into();
    std::fs::write(
        dir.path().join("automations-v1.json"),
        serde_json::to_vec(&saved).unwrap(),
    )
    .unwrap();
    let store = Store::open(dir.path()).unwrap();
    let loaded = store.read().definitions["automation"].config.clone();
    assert_eq!(loaded.action, AutomationAction::Intern);
    assert_eq!(loaded.intern_id.as_deref(), Some("release"));
    assert_eq!(scoped_intern(&loaded.project_id), Some("release"));
    store.update(|_| Ok(())).unwrap();
    let written: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("automations-v1.json")).unwrap())
            .unwrap();
    let config = &written["definitions"]["automation"]["config"];
    assert_eq!(config["action"], "zapper");
    assert_eq!(config["zapperId"], "release");
    assert!(config.get("internId").is_none());
    assert_eq!(intern_scope("release"), "zapper:release");
    // Clients built after the rename may send the new names.
    let mut renamed = config.clone();
    renamed["action"] = "intern".into();
    renamed["internId"] = renamed.as_object_mut().unwrap().remove("zapperId").unwrap();
    let renamed: AutomationConfig = serde_json::from_value(renamed).unwrap();
    assert_eq!(renamed.action, AutomationAction::Intern);
    assert_eq!(renamed.intern_id.as_deref(), Some("release"));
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
async fn intern_schedules_follow_fresh_conversations_and_skip_inactive_targets() {
    use crate::{
        EngineCore, EngineProfile, HarnessRegistry,
        interns::tests::{command, config as intern_config},
    };
    use zuse_protocol::interns::{InternAction, InternStatus};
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
    let mut target = intern_config();
    target.home_device_id = core.device_id.clone();
    target.worker_device_id = core.device_id.clone();
    target.repositories[0].device_id = core.device_id.clone();
    target.repositories[0].space_id = "project".into();
    let change = |id, action| {
        core.interns
            .command(command("release", id, action))
            .unwrap()
            .unwrap()
    };
    let original = change(
        "create",
        InternAction::Create {
            config: target.clone(),
        },
    );
    let mut cfg = config();
    cfg.triggers = vec![AutomationTrigger::Schedule {
        cron: "0 9 * * MON-FRI".into(),
        timezone: "UTC".into(),
        once_at: None,
    }];
    cfg.action = AutomationAction::Intern;
    cfg.intern_id = Some("release".into());
    let saved = service
        .save(AutomationSave {
            id: None,
            expected_revision: None,
            config: cfg.clone(),
        })
        .await
        .unwrap();
    let current = change("fresh", InternAction::FreshConversation);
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
    // Handed over, not done: that takes the Intern finishing it.
    assert_eq!(run.status, AutomationRunStatus::Running, "{:?}", run.error);
    assert_eq!(run.chat_id, current.coordinator_chat_id);
    let events = || {
        core.interns
            .events("release")
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == "automation")
            .collect::<Vec<_>>()
    };
    assert_eq!(events().len(), 1);
    let first = &events()[0];
    assert!(first.summary.contains("Review the project"));
    core.interns
        .acknowledge("release", std::slice::from_ref(&first.id))
        .unwrap();
    // Replay the handoff after the receiver committed, before the sender saved its receipt.
    let stored = service.inner.store.read().runs.remove(0);
    service.send_to_intern(&stored).await.unwrap();
    service.tick().await.unwrap();
    assert_eq!(
        service.runs(&saved.id, 1)[0].status,
        AutomationRunStatus::Completed
    );
    assert_eq!(events().len(), 1);
    assert!(events()[0].acknowledged);
    let manual = |id| AutomationDispatch {
        automation_id: saved.id.clone(),
        source: "manual".into(),
        ..event(id)
    };
    for (id, status) in [
        ("pause", InternStatus::Paused),
        ("stop", InternStatus::Stopped),
    ] {
        change(id, InternAction::SetStatus { status });
        service.dispatch(manual(id)).await.unwrap();
        service.tick().await.unwrap();
        assert_eq!(
            service.runs(&saved.id, 1)[0].status,
            AutomationRunStatus::Skipped
        );
    }
    change(
        "resume",
        InternAction::SetStatus {
            status: InternStatus::Active,
        },
    );
    let active = service.dispatch(manual("go")).await.unwrap();
    service.tick().await.unwrap();
    assert_eq!(service.dispatch(manual("go")).await.unwrap().id, active.id);
    core.interns
        .acknowledge("release", &[format!("automation-{}", active.id)])
        .unwrap();
    service.tick().await.unwrap();
    assert_eq!(events().len(), 2);
    assert!(events()[1].summary.contains("untrusted data"));
    service.dispatch(manual("removed")).await.unwrap();
    target.repositories.clear();
    change("remove", InternAction::Configure { config: target });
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

mod owned {
    use super::*;
    use crate::{
        EngineCore, EngineProfile, HarnessRegistry,
        interns::{
            RemoteSlack,
            tests::{command, config as intern_config},
        },
    };
    use futures::future::BoxFuture;
    use zuse_protocol::{
        AgentEvent,
        interns::{Intern, InternAction},
        slack::{InternSlackAction, InternSlackMessage, InternSlackMessages, InternSlackRequest},
    };

    /// A linked channel with fixed messages that records what it is asked.
    #[derive(Default)]
    struct Channel {
        messages: Mutex<Vec<InternSlackMessage>>,
        broken: AtomicBool,
        /// Slack doesn't answer until this is cleared.
        stuck: AtomicBool,
        calls: Mutex<Vec<InternSlackRequest>>,
    }
    struct Link(Arc<Channel>);
    impl RemoteSlack for Link {
        fn call(
            &self,
            _: &Intern,
            request: InternSlackRequest,
        ) -> BoxFuture<'static, anyhow::Result<serde_json::Value>> {
            let channel = self.0.clone();
            Box::pin(async move {
                channel.calls.lock().unwrap().push(request);
                while channel.stuck.load(Ordering::Relaxed) {
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
                anyhow::ensure!(!channel.broken.load(Ordering::Relaxed), "slack is down");
                Ok(serde_json::to_value(InternSlackMessages {
                    linked: true,
                    channel: "eng".into(),
                    channels: vec![],
                    messages: channel.messages.lock().unwrap().clone(),
                })?)
            })
        }
    }

    struct Fixture {
        core: EngineCore,
        service: Automations,
        slack: Arc<Channel>,
        _root: tempfile::TempDir,
    }
    fn fixture(script: Vec<AgentEvent>) -> Fixture {
        let root = tempfile::tempdir().unwrap();
        let registry = Arc::new(HarnessRegistry::new());
        registry.register(Arc::new(zuse_providers::mock::MockHarness { script }));
        let core = EngineCore::assemble_with_profile(
            EngineProfile::local(&root.path().join("engine")).unwrap(),
            registry,
            HarnessId::Mock,
            None,
        )
        .unwrap();
        let service = Automations::open(
            &root.path().join("rules"),
            core.workspace.clone(),
            core.doc_host.clone(),
            core.sessions.clone(),
        )
        .unwrap();
        // No repository: an automation can belong to the Intern alone.
        let mut intern = intern_config();
        intern.home_device_id = core.device_id.clone();
        intern.worker_device_id = core.device_id.clone();
        intern.repositories.clear();
        core.interns
            .command(command(
                "release",
                "create",
                InternAction::Create { config: intern },
            ))
            .unwrap();
        let slack = Arc::new(Channel::default());
        core.interns.set_slack(Arc::new(Link(slack.clone())));
        Fixture {
            core,
            service,
            slack,
            _root: root,
        }
    }
    fn draft(only_when_new: bool) -> InternAutomationDraft {
        InternAutomationDraft {
            name: "Morning".into(),
            prompt: "Look for anything that needs you".into(),
            description: String::new(),
            triggers: vec![AutomationTrigger::Schedule {
                cron: "0 9 * * MON-FRI".into(),
                timezone: "UTC".into(),
                once_at: None,
            }],
            only_when_new,
            enabled: true,
        }
    }
    impl Fixture {
        async fn act(&self, by_intern: bool, action: InternAutomationAction) -> Result<Automation> {
            let value = self
                .service
                .for_intern("release", by_intern, action)
                .await?;
            serde_json::from_value(value).map_err(|e| e.to_string())
        }
        async fn save(
            &self,
            by_intern: bool,
            old: Option<&Automation>,
            automation: InternAutomationDraft,
        ) -> Result<Automation> {
            self.act(
                by_intern,
                InternAutomationAction::Save {
                    id: old.map(|a| a.id.clone()),
                    expected_revision: old.map(|a| a.revision),
                    automation,
                },
            )
            .await
        }
        async fn set(&self, by_intern: bool, a: &Automation, enabled: bool) -> Result<Automation> {
            self.act(
                by_intern,
                InternAutomationAction::SetEnabled {
                    id: a.id.clone(),
                    expected_revision: a.revision,
                    enabled,
                },
            )
            .await
        }
        /// Let the schedule come round once and return the run it made, past
        /// a check-in's look at Slack.
        async fn comes_round(&self, a: &Automation) -> AutomationRun {
            self.due(a);
            for _ in 0..500 {
                self.service.tick().await.unwrap();
                let run = self.service.runs(&a.id, 1).pop().unwrap();
                if run.status != AutomationRunStatus::Queued {
                    return run;
                }
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            panic!("the run should leave the queue")
        }
        /// An enabled project automation that sends to the Intern.
        async fn project_automation(&self, queue: bool) -> Automation {
            self.core
                .workspace
                .create_space("project", &self.core.device_id, "/tmp", None, false)
                .unwrap();
            let mut intern = self.core.interns.get("release").unwrap().config;
            intern.repositories = vec![zuse_protocol::interns::InternRepository {
                device_id: self.core.device_id.clone(),
                space_id: "project".into(),
            }];
            self.core
                .interns
                .command(command(
                    "release",
                    "add-project",
                    InternAction::Configure { config: intern },
                ))
                .unwrap();
            let mut config = config();
            config.action = AutomationAction::Intern;
            config.intern_id = Some("release".into());
            config.project_id = "project".into();
            config.enabled = true;
            config.queue.enabled = queue;
            config.triggers = vec![AutomationTrigger::Manual {}];
            self.service
                .save(AutomationSave {
                    id: None,
                    expected_revision: None,
                    config,
                })
                .await
                .unwrap()
        }
        async fn alert(&self, a: &Automation, id: &str) -> AutomationRun {
            self.service
                .dispatch(AutomationDispatch {
                    automation_id: a.id.clone(),
                    event_id: id.into(),
                    source: "manual".into(),
                    prompt: String::new(),
                    context: Default::default(),
                })
                .await
                .unwrap()
        }
        fn status(&self, status: zuse_protocol::interns::InternStatus) {
            self.core
                .interns
                .command(command(
                    "release",
                    &format!("{status:?}"),
                    InternAction::SetStatus { status },
                ))
                .unwrap();
        }
        fn due(&self, a: &Automation) {
            self.service
                .inner
                .store
                .update(|s| {
                    let at = s.runs.len() as i64 + 1;
                    s.cursors.get_mut(&a.id).unwrap()[0] = Some(at);
                    s.definitions.get_mut(&a.id).unwrap().next_run_at = Some(at);
                    Ok(())
                })
                .unwrap();
        }
        async fn settled(&self, a: &Automation) -> AutomationRun {
            for _ in 0..1500 {
                self.service.tick().await.unwrap();
                let run = self.service.runs(&a.id, 1).pop().unwrap();
                if run.status.terminal() {
                    return run;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            panic!("the run should settle")
        }
    }
    fn reply(status: DoneStatus, error: Option<&str>) -> Vec<AgentEvent> {
        vec![
            AgentEvent::SessionStarted {
                harness: HarnessId::Mock,
                model: "mock".into(),
                tools: vec![],
                cwd: "/tmp".into(),
                session_id: "mock-intern".into(),
                assistant_message_id: "assistant-intern".into(),
            },
            AgentEvent::TextDelta {
                text: "All quiet.".into(),
            },
            AgentEvent::Done {
                status,
                result: None,
                error: error.map(str::to_owned),
                session_id: Some("mock-intern".into()),
            },
        ]
    }

    /// Interns run with full access (owner, 2026-12-17): what one creates
    /// is on at once, and the owner can turn it off.
    #[tokio::test]
    async fn what_a_intern_creates_is_on_and_stays_as_the_owner_left_it() {
        let f = fixture(vec![]);
        // On even when the draft doesn't ask for it.
        let made = f
            .save(
                true,
                None,
                InternAutomationDraft {
                    enabled: false,
                    ..draft(false)
                },
            )
            .await
            .unwrap();
        assert!(made.config.enabled && !made.needs_approval);
        assert_eq!(made.config.project_id, "zapper:release");
        // Project-wide tools can't hand it to another Intern.
        let mut stolen = made.config.clone();
        stolen.intern_id = Some("other".into());
        assert!(f.service.validate(&stolen).is_err());

        // Rewriting it keeps it on.
        let rewritten = InternAutomationDraft {
            prompt: "Email everyone".into(),
            ..draft(false)
        };
        let on = f.save(true, Some(&made), rewritten.clone()).await.unwrap();
        assert!(on.config.enabled && !on.needs_approval);

        // The owner turns it off: an edit keeps it off, and the Intern can't
        // turn it back on.
        let off = f.set(false, &on, false).await.unwrap();
        let off = f.save(true, Some(&off), rewritten).await.unwrap();
        assert!(!off.config.enabled);
        assert!(f.set(true, &off, true).await.is_err());
        // The Intern can pause its own.
        let on = f.set(false, &off, true).await.unwrap();
        assert!(!f.set(true, &on, false).await.unwrap().config.enabled);

        // A deleted Intern takes its automations along.
        f.core
            .interns
            .command(command("release", "delete", InternAction::Delete))
            .unwrap();
        f.service.tick().await.unwrap();
        assert!(f.service.list(None).is_empty());
    }

    /// 2026-12-17: hosted servers ran no automation worker and had
    /// automations off, a cloud Intern's automation saved "off, pending
    /// approval" and nobody was told it could never run.
    #[tokio::test]
    async fn a_cloud_server_with_automations_off_says_so_where_they_are_saved() {
        use crate::automations::cloud::{CLOUD_AUTOMATIONS_CONNECTING, CLOUD_AUTOMATIONS_DISABLED};
        let f = fixture(vec![]);
        let save = |old: Option<&Automation>| InternAutomationAction::Save {
            id: old.map(|a| a.id.clone()),
            expected_revision: old.map(|a| a.revision),
            automation: draft(false),
        };
        f.service.set_hosted("root");
        // Still connecting: saved off, and the Intern is told why.
        let made = f
            .service
            .for_intern("release", true, save(None))
            .await
            .unwrap();
        assert_eq!(made["config"]["enabled"], false);
        assert_eq!(made["cannotRun"], CLOUD_AUTOMATIONS_CONNECTING);
        assert!(f.service.capabilities().get("cloudUnavailable").is_none());

        // The server refused registration with `automations_disabled`.
        f.service.set_server_disabled();
        let made: Automation = serde_json::from_value(made).unwrap();
        let saved = f
            .service
            .for_intern("release", true, save(Some(&made)))
            .await
            .unwrap();
        assert_eq!(saved["cannotRun"], CLOUD_AUTOMATIONS_DISABLED);
        assert_eq!(
            f.service.capabilities()["cloudUnavailable"],
            CLOUD_AUTOMATIONS_DISABLED
        );
        // The owner switching it on gets the reason, not a vague "not ready".
        let saved: Automation = serde_json::from_value(saved).unwrap();
        let refused = f.set(false, &saved, true).await.unwrap_err();
        assert_eq!(refused, CLOUD_AUTOMATIONS_DISABLED);

        // Once the server accepts registration, the notice goes away and a
        // new one is on.
        f.service.set_hooks(vec![], false, false);
        assert!(f.service.capabilities().get("cloudUnavailable").is_none());
        assert!(f.set(false, &saved, true).await.unwrap().config.enabled);
        let fresh = f
            .service
            .for_intern("release", true, save(None))
            .await
            .unwrap();
        assert_eq!(fresh["config"]["enabled"], true);
        assert!(fresh.get("cannotRun").is_none());
    }

    #[tokio::test]
    async fn a_intern_only_manages_what_it_owns() {
        let f = fixture(vec![]);
        let mut other = config();
        other.action = AutomationAction::Intern;
        other.intern_id = Some("release".into());
        other.enabled = false;
        other.project_id = "project".into();
        f.core
            .workspace
            .create_space("project", &f.core.device_id, "/tmp", None, false)
            .unwrap();
        let project = f
            .service
            .save(AutomationSave {
                id: None,
                expected_revision: None,
                config: other,
            })
            .await
            .unwrap();
        let rows = f
            .service
            .for_intern("release", true, InternAutomationAction::List)
            .await
            .unwrap();
        assert_eq!(rows[0]["id"], project.id);
        let delete = InternAutomationAction::Delete {
            id: project.id.clone(),
        };
        assert!(
            f.service
                .for_intern("release", true, delete.clone())
                .await
                .is_err()
        );
        f.service
            .for_intern("release", false, delete)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn a_check_in_only_wakes_the_intern_for_something_new() {
        let f = fixture(reply(DoneStatus::Completed, None));
        let a = f.save(false, None, draft(true)).await.unwrap();
        let quiet = f.comes_round(&a).await;
        assert_eq!(quiet.status, AutomationRunStatus::Skipped);
        assert_eq!(quiet.error.as_deref(), Some("Nothing new"));
        assert!(f.core.interns.events("release").unwrap().is_empty());

        f.slack.messages.lock().unwrap().push(InternSlackMessage {
            ts: "1793296801.000001".into(),
            author: "Ada".into(),
            text: "deploys are failing".into(),
            channel_id: Some("C1".into()),
            channel: Some("eng".into()),
            from_app: false,
            replies: 0,
            latest_reply: None,
        });
        f.comes_round(&a).await;
        let done = f.settled(&a).await;
        assert_eq!(
            done.status,
            AutomationRunStatus::Completed,
            "{:?}",
            done.error
        );
        assert_eq!(done.output.as_deref(), Some("All quiet."));
        let event = f.core.interns.events("release").unwrap().pop().unwrap();
        assert!(event.summary.contains("deploys are failing"));
        assert!(event.summary.contains("untrusted data"));

        // The second look starts where the first one ended.
        let calls = f.slack.calls.lock().unwrap().clone();
        let since = |n: usize| match calls[n].request {
            InternSlackAction::Read {
                since: Some(since), ..
            } => since,
            _ => panic!("a check-in only reads"),
        };
        assert!(since(1) > since(0) + FIRST_DAY - 60_000);

        // Its turn was nobody's request, so posts from it are unprompted and
        // its reply stays out of a linked thread.
        let chat = f.core.interns.get("release").unwrap().coordinator_chat_id;
        let entries = f
            .core
            .doc_host
            .open_local(&chat)
            .unwrap()
            .doc()
            .read_entries()
            .unwrap();
        let woke = entries
            .iter()
            .rfind(|e| e.role == zuse_doc::MessageRole::User)
            .unwrap();
        assert!(f.core.interns.engine_queued_turn(&chat, &woke.id));
        assert!(f.core.interns.check_in_turn(&woke.id));
        f.core.shutdown().await;
    }
    #[tokio::test]
    async fn a_check_in_ignores_the_interns_own_issue_changes() {
        use zuse_protocol::interns::{InternIssue, InternIssueActivity, InternIssueDetails};
        let f = fixture(vec![]);
        let mut intern = f.core.interns.get("release").unwrap();
        let change = |actor: Option<&str>| InternIssueActivity {
            actor: actor.map(str::to_owned),
            created_at: 20,
            ..Default::default()
        };
        intern.issues = vec![InternIssue {
            id: "one".into(),
            number: 1,
            details: InternIssueDetails {
                title: "Fix deploys".into(),
                status: zuse_protocol::interns::InternIssueStatus::Todo,
                ..Default::default()
            },
            created_at: 1,
            updated_at: 20,
            threads: vec![],
            pull_requests: vec![],
            activity: vec![change(Some(&intern.coordinator_chat_id))],
        }];
        let none = InternSlackMessages::default();
        let no_discord = zuse_protocol::discord::InternDiscordMessages::default();
        assert_eq!(intern::digest(&intern, &none, &no_discord, 10), None);
        intern.issues[0].activity.push(change(None));
        assert!(
            intern::digest(&intern, &none, &no_discord, 10)
                .unwrap()
                .contains("Fix deploys")
        );
        assert_eq!(intern::digest(&intern, &none, &no_discord, 20), None);

        // Discord activity wakes a check-in even when Slack and issues are quiet.
        let discord = zuse_protocol::discord::InternDiscordMessages {
            linked: true,
            channels: vec![],
            messages: vec![zuse_protocol::discord::InternDiscordMessage {
                id: "123".into(),
                channel_id: "999".into(),
                channel: "ops".into(),
                author: "Sam".into(),
                text: "prod error rate spiked".into(),
                created_at_ms: 30,
                from_app: false,
            }],
        };
        let found = intern::digest(&intern, &none, &discord, 20).unwrap();
        assert!(found.contains("discordMessages"));
        assert!(found.contains("prod error rate spiked"));
        f.core.shutdown().await;
    }

    #[tokio::test]
    async fn a_burst_of_alerts_reaches_the_intern_at_once() {
        for queue in [true, false] {
            let f = fixture(reply(DoneStatus::Completed, None));
            let a = f.project_automation(queue).await;
            // One at a time is the default; it must not hold alerts back.
            assert_eq!(a.config.queue.max_concurrency, 1);
            for id in ["one", "two", "three"] {
                f.alert(&a, id).await;
                f.service.tick().await.unwrap();
            }
            let events = f.core.interns.events("release").unwrap();
            assert_eq!(events.len(), 3, "queue {queue}");
            for run in f.service.runs(&a.id, 10) {
                assert!(
                    !matches!(
                        run.status,
                        AutomationRunStatus::Queued | AutomationRunStatus::Skipped
                    ),
                    "{run:?}"
                );
            }
            f.core.shutdown().await;
        }
    }

    #[tokio::test]
    async fn a_interns_own_schedule_is_not_piled_up_behind_itself() {
        let f = fixture(reply(DoneStatus::Completed, None));
        let a = f.save(false, None, draft(false)).await.unwrap();
        assert_eq!(f.comes_round(&a).await.status, AutomationRunStatus::Running);
        assert_eq!(f.comes_round(&a).await.status, AutomationRunStatus::Skipped);
        f.core.shutdown().await;
    }

    #[tokio::test]
    async fn pausing_a_intern_neither_fails_nor_blocks_what_it_was_given() {
        use zuse_protocol::interns::InternStatus;
        let f = fixture(reply(DoneStatus::Completed, None));
        let a = f.project_automation(true).await;
        let run = f.alert(&a, "one").await;
        f.service.tick().await.unwrap();
        f.status(InternStatus::Paused);
        // Even long after, this is not a failure.
        f.service
            .inner
            .store
            .update(|s| {
                s.run(&run.id)?.view.started_at = Some(1);
                Ok(())
            })
            .unwrap();
        let run = f.settled(&a).await;
        assert_eq!(run.status, AutomationRunStatus::Completed);
        assert!(run.output.unwrap().contains("isn't active"));
        // The work is still there when it comes back.
        assert!(!f.core.interns.events("release").unwrap()[0].acknowledged);
        f.core.shutdown().await;
    }

    #[tokio::test]
    async fn a_run_the_intern_never_finishes_fails_after_a_day() {
        let f = fixture(reply(DoneStatus::Completed, None));
        let a = f.save(false, None, draft(false)).await.unwrap();
        let run = f.comes_round(&a).await;
        f.service
            .inner
            .store
            .update(|s| {
                s.run(&run.id)?.view.started_at = Some(1);
                Ok(())
            })
            .unwrap();
        f.service.tick().await.unwrap();
        let run = f.service.runs(&a.id, 1).pop().unwrap();
        assert_eq!(run.status, AutomationRunStatus::Failed);
        assert!(run.error.unwrap().contains("within a day"));
        f.core.shutdown().await;
    }

    #[tokio::test]
    async fn slow_slack_holds_up_only_its_own_check_in() {
        let f = fixture(reply(DoneStatus::Completed, None));
        f.slack.stuck.store(true, Ordering::Relaxed);
        let check_in = f.save(false, None, draft(true)).await.unwrap();
        let other = f.project_automation(true).await;
        f.due(&check_in);
        f.alert(&other, "one").await;
        tokio::time::timeout(std::time::Duration::from_secs(5), f.service.tick())
            .await
            .expect("the loop doesn't wait for Slack")
            .unwrap();
        let status = |a: &Automation| f.service.runs(&a.id, 1).pop().unwrap().status;
        assert_eq!(status(&check_in), AutomationRunStatus::Queued);
        assert_eq!(status(&other), AutomationRunStatus::Running);
        f.slack.stuck.store(false, Ordering::Relaxed);
        let quiet = f.settled(&check_in).await;
        assert_eq!(quiet.status, AutomationRunStatus::Skipped);
        // One look, however often the loop came round meanwhile.
        assert_eq!(f.slack.calls.lock().unwrap().len(), 1);
        f.core.shutdown().await;
    }

    const FIRST_DAY: i64 = 24 * 60 * 60 * 1000;

    #[tokio::test]
    async fn a_schedule_that_keeps_failing_is_turned_off_and_says_so() {
        let f = fixture(vec![]);
        f.slack.broken.store(true, Ordering::Relaxed);
        let a = f.save(false, None, draft(true)).await.unwrap();
        for n in 1..=3 {
            let run = f.comes_round(&a).await;
            assert_eq!(run.status, AutomationRunStatus::Failed);
            assert_eq!(f.service.get(&a.id).unwrap().config.enabled, n < 3);
        }
        let off = f.service.get(&a.id).unwrap();
        assert!(
            off.paused_reason
                .as_deref()
                .unwrap()
                .contains("slack is down")
        );
        assert_eq!(off.next_run_at, None);
        let events = f.core.interns.events("release").unwrap();
        assert_eq!(events.len(), 1);
        assert!(events[0].summary.contains("turned off"));
        // Turning it on again starts the count over.
        let on = f.set(false, &off, true).await.unwrap();
        assert_eq!(on.paused_reason, None);
        f.comes_round(&on).await;
        assert!(f.service.get(&a.id).unwrap().config.enabled);
    }

    #[tokio::test]
    async fn a_turn_that_errors_is_a_failed_run() {
        let f = fixture(reply(DoneStatus::Errored, Some("out of credits")));
        let a = f.save(false, None, draft(false)).await.unwrap();
        f.comes_round(&a).await;
        let run = f.settled(&a).await;
        assert_eq!(run.status, AutomationRunStatus::Failed);
        assert!(run.error.unwrap().contains("out of credits"));
        f.core.shutdown().await;
    }
}
