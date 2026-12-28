//! The chats that would be cut off if the computer went to sleep now.
use super::*;

impl SessionsEngine {
    /// Chats with a working turn, a background agent or a live call, and every
    /// later change. A chat that waits for the person is not at work, however
    /// long it waits. Neither is one that only left a process running, such as
    /// a dev server: nothing says when that ends.
    pub(crate) fn watch_chats_at_work(&self) -> watch::Receiver<Vec<String>> {
        let mut sessions = self.inner.sessions_tx.subscribe();
        let mut calls = self.inner.calls_changed.subscribe();
        let (at_work, watcher) = watch::channel(self.chats_at_work());
        // The task must not keep a retired engine alive.
        let inner = Arc::downgrade(&self.inner);
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = at_work.closed() => return,
                    changed = sessions.changed() => if changed.is_err() { return },
                    changed = calls.changed() => if changed.is_err() { return },
                }
                let Some(inner) = inner.upgrade() else { return };
                let now = SessionsEngine { inner }.chats_at_work();
                at_work.send_if_modified(|before| {
                    let changed = *before != now;
                    *before = now;
                    changed
                });
            }
        });
        watcher
    }

    fn chats_at_work(&self) -> Vec<String> {
        let mut calls = std::collections::HashSet::new();
        let mut agents = std::collections::HashSet::new();
        for (chat_id, run) in lock(&self.inner.runs).iter() {
            if run.voice_active.live() {
                calls.insert(chat_id.clone());
            }
            if run.turn.background_agents_live() {
                agents.insert(chat_id.clone());
            }
        }
        let mut chats: Vec<String> = lock(&self.inner.statuses)
            .iter()
            .filter(|(chat_id, session)| {
                is_working(session)
                    || calls.contains(*chat_id)
                    || session.status != SessionStatus::AwaitingInput
                        && (session.running_subagents > 0 || agents.contains(*chat_id))
            })
            .map(|(chat_id, _)| chat_id.clone())
            .collect();
        chats.sort();
        self.unarchived(chats)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::request;
    use super::*;
    use zuse_protocol::BackgroundTaskKind;

    enum Step {
        Say(AgentEvent),
        Background(Vec<zuse_providers::LiveBackgroundTask>),
        Ask,
    }

    /// An agent that does what the test tells it.
    struct Scripted(Mutex<Option<mpsc::UnboundedReceiver<Step>>>);

    #[async_trait::async_trait]
    impl Harness for Scripted {
        fn id(&self) -> HarnessId {
            HarnessId::Codex
        }
        fn display_name(&self) -> &str {
            "Scripted"
        }
        fn supports_steering(&self) -> bool {
            true
        }
        fn steering_mode(&self) -> zuse_protocol::SteeringMode {
            zuse_protocol::SteeringMode::StepBoundary
        }
        fn reasoning_levels(&self) -> &[zuse_protocol::ReasoningLevel] {
            &[]
        }
        async fn models(&self) -> Result<Vec<zuse_protocol::Model>, zuse_providers::HarnessError> {
            Ok(vec![])
        }
        async fn run(
            &self,
            request: RunRequest,
            controls: RunControls,
        ) -> Result<
            futures::stream::BoxStream<'static, Result<AgentEvent, zuse_providers::HarnessError>>,
            zuse_providers::HarnessError,
        > {
            let start = AgentEvent::SessionStarted {
                harness: HarnessId::Codex,
                model: request.model.unwrap_or_default(),
                tools: vec![],
                cwd: request.cwd,
                session_id: "scripted".into(),
                assistant_message_id: "assistant".into(),
            };
            let steps = lock(&self.0).take().expect("the agent runs once");
            let script = futures::stream::unfold(
                (steps, controls, None),
                |(mut steps, controls, mut answer)| async move {
                    loop {
                        match steps.recv().await? {
                            Step::Say(event) => {
                                return Some((Ok(event), (steps, controls, answer)));
                            }
                            Step::Background(tasks) => controls.turn.set_background_tasks(tasks),
                            Step::Ask => {
                                answer = Some((controls.request_input)(vec![UserInputQuestion {
                                    id: "which".into(),
                                    header: "Which".into(),
                                    question: "Which one?".into(),
                                    options: vec![],
                                    multi_select: false,
                                    approval_prompt: None,
                                    approval: None,
                                    prefill: None,
                                    multiline: false,
                                    takes_files: false,
                                }]));
                            }
                        }
                    }
                },
            );
            Ok(futures::stream::iter([Ok(start)]).chain(script).boxed())
        }
    }

    fn task(kind: BackgroundTaskKind, agents: bool) -> zuse_providers::LiveBackgroundTask {
        zuse_providers::LiveBackgroundTask {
            id: "task".into(),
            kind,
            agents,
            description: "work".into(),
            command: None,
            stoppable: false,
        }
    }

    fn done(status: DoneStatus) -> Step {
        Step::Say(AgentEvent::Done {
            status,
            result: None,
            error: None,
            session_id: None,
        })
    }

    struct World {
        _folder: tempfile::TempDir,
        core: crate::EngineCore,
        agent: mpsc::UnboundedSender<Step>,
        at_work: watch::Receiver<Vec<String>>,
    }

    impl World {
        async fn with_a_turn() -> Self {
            let folder = tempfile::tempdir().unwrap();
            let (agent, steps) = mpsc::unbounded_channel();
            let registry = HarnessRegistry::new();
            registry.register(Arc::new(Scripted(Mutex::new(Some(steps)))));
            let core = crate::EngineCore::assemble(
                folder.path(),
                Arc::new(registry),
                HarnessId::Codex,
                None,
            )
            .unwrap();
            let at_work = core.sessions.watch_chats_at_work();
            assert!(at_work.borrow().is_empty());
            core.sessions
                .dispatch("chat", HarnessId::Codex, request(), Some("go".into()))
                .await
                .unwrap();
            let mut world = Self {
                _folder: folder,
                core,
                agent,
                at_work,
            };
            world.works(true).await;
            world
        }

        async fn works(&mut self, works: bool) {
            let settled = self.at_work.wait_for(|chats| !chats.is_empty() == works);
            tokio::time::timeout(std::time::Duration::from_secs(20), settled)
                .await
                .unwrap_or_else(|_| panic!("at work never became {works}"))
                .unwrap();
        }

        async fn has_status(&self, status: SessionStatus) {
            let mut sessions = self.core.sessions.watch_sessions();
            let settled = sessions.wait_for(|all| all.iter().any(|row| row.status == status));
            tokio::time::timeout(std::time::Duration::from_secs(20), settled)
                .await
                .unwrap_or_else(|_| panic!("the chat never became {status:?}"))
                .unwrap();
        }

        fn agent(&self, step: Step) {
            self.agent.send(step).ok().unwrap();
        }
    }

    #[tokio::test]
    async fn a_turn_is_work_until_it_ends_or_fails() {
        for status in [DoneStatus::Completed, DoneStatus::Errored] {
            let mut world = World::with_a_turn().await;
            world.agent(done(status));
            world.works(false).await;
            world.core.shutdown().await;
        }
    }

    #[tokio::test]
    async fn a_question_is_not_work() {
        let mut world = World::with_a_turn().await;
        world.agent(Step::Ask);
        world.has_status(SessionStatus::AwaitingInput).await;
        world.works(false).await;
        world.core.shutdown().await;
    }

    #[tokio::test]
    async fn a_background_agent_is_work_and_a_dev_server_is_not() {
        let mut world = World::with_a_turn().await;
        world.agent(Step::Background(vec![task(
            BackgroundTaskKind::Agent,
            true,
        )]));
        world.agent(done(DoneStatus::Completed));
        world.has_status(SessionStatus::Idle).await;
        assert_eq!(*world.at_work.borrow(), ["chat"]);
        world.agent(Step::Background(vec![task(
            BackgroundTaskKind::Shell,
            false,
        )]));
        world.works(false).await;
        assert!(world.core.sessions.holds_background_work("chat"));
        world.core.shutdown().await;
    }

    #[tokio::test]
    async fn a_call_is_work_while_it_lasts() {
        let mut world = World::with_a_turn().await;
        world.agent(done(DoneStatus::Completed));
        world.works(false).await;
        let call = lock(&world.core.sessions.inner.runs)["chat"]
            .voice_active
            .call();
        world.works(true).await;
        drop(call);
        world.works(false).await;
        world.core.shutdown().await;
    }
}
