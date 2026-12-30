use super::super::tests::request;
use super::*;
use zuse_protocol::ChatConfig;

const CHAT: &str = "chat";
const LONG: u64 = 240_000;

/// Looks often, and compacts right after the turn.
const QUICK: Pace = Pace {
    lead_ms: 60 * 60_000,
    settle_ms: 0,
    look_again: Duration::from_millis(20),
};

/// Answers each message, and says how full and until when cached the chat is.
struct Claude {
    id: HarnessId,
    tokens: u64,
    cached_for_ms: i64,
    /// Whether `/compact` works.
    compacts: bool,
    asked: mpsc::UnboundedSender<String>,
}

#[async_trait::async_trait]
impl Harness for Claude {
    fn id(&self) -> HarnessId {
        self.id
    }
    fn display_name(&self) -> &str {
        "Claude"
    }
    fn supports_steering(&self) -> bool {
        false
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
        _: RunControls,
    ) -> Result<
        futures::stream::BoxStream<'static, Result<AgentEvent, zuse_providers::HarnessError>>,
        zuse_providers::HarnessError,
    > {
        let compacted = self.compacts && request.prompt == COMMAND;
        self.asked.send(request.prompt).unwrap();
        let events = [
            AgentEvent::SessionStarted {
                harness: self.id,
                model: request.model.unwrap_or_default(),
                tools: vec![],
                cwd: request.cwd,
                session_id: "session".into(),
                assistant_message_id: new_id(),
            },
            AgentEvent::ContextUsage {
                tokens: Some(if compacted { 9_000 } else { self.tokens }),
                window: Some(1_000_000),
            },
            AgentEvent::PromptCache {
                expires_at: now_ms() + self.cached_for_ms,
            },
            AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: None,
            },
        ];
        Ok(futures::stream::iter(events.map(Ok)).boxed())
    }
}

struct World {
    folder: tempfile::TempDir,
    core: crate::EngineCore,
    asked: mpsc::UnboundedReceiver<String>,
}

impl World {
    /// A chat whose first turn just ended.
    async fn new(
        when: CompactIdleWhen,
        claude: impl FnOnce(mpsc::UnboundedSender<String>) -> Claude,
    ) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let (sender, asked) = mpsc::unbounded_channel();
        let claude = claude(sender);
        let harness = claude.id;
        let registry = Arc::new(HarnessRegistry::new());
        let core =
            crate::EngineCore::assemble(folder.path(), registry.clone(), harness, None).unwrap();
        // Afterwards: an engine brings its own Zuse agent.
        registry.register(Arc::new(claude));
        core.sessions.set_compact_idle(CompactIdleSettings { when });
        core.sessions.follow_idle_chats(QUICK);
        let device = core.device_id.clone();
        let mut world = Self {
            folder,
            core,
            asked,
        };
        let mut request = request();
        request.cwd = world.folder.path().to_string_lossy().into_owned();
        let config = ChatConfig {
            harness,
            model: request.model.clone(),
            reasoning: None,
            model_options: Default::default(),
            sandbox: request.sandbox,
            plan: false,
        };
        world
            .core
            .workspace
            .create_chat(
                CHAT,
                None,
                Some(&device),
                Some(config),
                Some(request.cwd.clone()),
            )
            .unwrap();
        world
            .core
            .sessions
            .dispatch(CHAT, harness, request, Some("first".into()))
            .await
            .unwrap();
        assert_eq!(world.next_message().await.as_deref(), Some("first"));
        world.turn_ends(|_| true).await;
        world
    }

    async fn turn_ends(&self, is: impl Fn(&Session) -> bool) -> Session {
        let mut sessions = self.core.sessions.watch_sessions();
        let ended = |row: &Session| {
            row.status == SessionStatus::Idle && row.last_completed_turn.is_some() && is(row)
        };
        let rows = tokio::time::timeout(
            Duration::from_secs(20),
            sessions.wait_for(|rows| rows.iter().any(&ended)),
        )
        .await
        .expect("the turn never ended")
        .unwrap();
        rows.iter().find(|row| ended(row)).unwrap().clone()
    }

    async fn next_message(&mut self) -> Option<String> {
        tokio::time::timeout(Duration::from_secs(20), self.asked.recv())
            .await
            .ok()
            .flatten()
    }

    /// Long enough for the quick pace to have acted many times.
    async fn hears_nothing(&mut self) {
        let heard = tokio::time::timeout(Duration::from_millis(400), self.asked.recv()).await;
        assert!(heard.is_err(), "sent {heard:?}");
    }

    fn offered(&self) -> bool {
        self.core.sessions.compact_idle_offer(CHAT).offered
    }
}

fn cached(tokens: u64, cached_for_ms: i64) -> impl FnOnce(mpsc::UnboundedSender<String>) -> Claude {
    move |asked| Claude {
        id: HarnessId::ClaudeCode,
        tokens,
        cached_for_ms,
        compacts: true,
        asked,
    }
}

#[test]
fn it_is_due_shortly_before_the_cache_expires_but_not_right_after_the_answer() {
    let minute = 60_000;
    for (cached_for, due) in [
        (60 * minute, Some(58 * minute)),
        (5 * minute, Some(3 * minute)),
        // Most of the time went into a long answer.
        (2 * minute, Some(minute)),
        (minute, None),
        (-minute, None),
    ] {
        assert_eq!(PACE.due(0, cached_for), due, "{cached_for}");
    }
}

#[tokio::test]
async fn a_long_chat_is_compacted_once_and_without_alerting_the_person() {
    let mut world = World::new(CompactIdleWhen::BeforeExpiry, cached(LONG, 300_000)).await;
    assert_eq!(world.next_message().await.as_deref(), Some(COMMAND));
    world
        .turn_ends(|row| row.last_completed_turn_automatic)
        .await;
    world.hears_nothing().await;
    assert!(!world.offered());
    world.core.shutdown().await;
}

#[tokio::test]
async fn a_compaction_that_did_not_work_is_not_tried_again() {
    let mut world = World::new(CompactIdleWhen::BeforeExpiry, |asked| Claude {
        compacts: false,
        ..cached(LONG, 300_000)(asked)
    })
    .await;
    assert_eq!(world.next_message().await.as_deref(), Some(COMMAND));
    world
        .turn_ends(|row| row.last_completed_turn_automatic)
        .await;
    world.hears_nothing().await;
    world.core.shutdown().await;
}

#[tokio::test]
async fn nothing_is_sent_unless_it_was_chosen_and_is_worth_it() {
    for (when, tokens, cached_for_ms) in [
        (CompactIdleWhen::OnReturn, LONG, 300_000),
        (CompactIdleWhen::Never, LONG, 300_000),
        (CompactIdleWhen::BeforeExpiry, 20_000, 300_000),
        // Too late: reading the chat again is what this avoids.
        (CompactIdleWhen::BeforeExpiry, LONG, -1),
    ] {
        let mut world = World::new(when, cached(tokens, cached_for_ms)).await;
        world.hears_nothing().await;
        world.core.shutdown().await;
    }
}

#[tokio::test]
async fn it_is_offered_once_the_cache_expired() {
    for (when, tokens, cached_for_ms, offered) in [
        (CompactIdleWhen::OnReturn, LONG, -1, true),
        // The time was missed, for example while the computer slept.
        (CompactIdleWhen::BeforeExpiry, LONG, -1, true),
        (CompactIdleWhen::Never, LONG, -1, false),
        (CompactIdleWhen::OnReturn, 20_000, -1, false),
        (CompactIdleWhen::OnReturn, LONG, 300_000, false),
    ] {
        let world = World::new(when, cached(tokens, cached_for_ms)).await;
        assert_eq!(
            world.offered(),
            offered,
            "{when:?} {tokens} {cached_for_ms}"
        );
        world.core.shutdown().await;
    }
}

#[tokio::test]
async fn other_agents_and_messages_that_wait_get_no_offer() {
    let world = World::new(CompactIdleWhen::OnReturn, |asked| Claude {
        id: HarnessId::Codex,
        ..cached(LONG, -1)(asked)
    })
    .await;
    assert!(!world.offered());
    world.core.shutdown().await;

    let world = World::new(CompactIdleWhen::OnReturn, |asked| Claude {
        id: HarnessId::Zuse,
        ..cached(LONG, -1)(asked)
    })
    .await;
    assert!(world.offered());
    world.core.shutdown().await;

    let world = World::new(CompactIdleWhen::OnReturn, cached(LONG, -1)).await;
    assert!(world.offered());
    world.core.doc_host.pause_chat_queue(CHAT).unwrap();
    world
        .core
        .doc_host
        .queue_message(CHAT, "next", vec![])
        .unwrap();
    assert!(!world.offered());
    world.core.shutdown().await;
}

#[tokio::test]
async fn the_offer_follows_the_clock_and_the_setting() {
    let world = World::new(CompactIdleWhen::OnReturn, cached(LONG, 1_500)).await;
    let mut offer = world
        .core
        .sessions
        .follow_offer(CHAT.into(), QUICK)
        .unwrap();
    assert!(!offer.borrow().offered);
    for (when, offered) in [
        (CompactIdleWhen::OnReturn, true),
        (CompactIdleWhen::Never, false),
        (CompactIdleWhen::BeforeExpiry, true),
    ] {
        world
            .core
            .sessions
            .set_compact_idle(CompactIdleSettings { when });
        tokio::time::timeout(
            Duration::from_secs(20),
            offer.wait_for(|offer| offer.offered == offered),
        )
        .await
        .unwrap_or_else(|_| panic!("{when:?} never led to {offered}"))
        .unwrap();
    }
    world.core.shutdown().await;
}
