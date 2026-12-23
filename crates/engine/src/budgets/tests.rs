//! The whole engine with a turn the test ends and costs the test writes.
use super::*;
use crate::{EngineCore, HarnessRegistry};
use futures::StreamExt;
use futures::stream::BoxStream;
use zuse_protocol::automation::*;
use zuse_protocol::{
    AgentEvent, ChatConfig, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
};
use zuse_providers::{Harness, HarnessError, RunControls};

const CHAT: &str = "chat-budget";
const DOLLAR: i64 = 1_000_000;

struct Held {
    finish: tokio::sync::broadcast::Sender<()>,
    prompts: Mutex<Vec<String>>,
}
#[async_trait::async_trait]
impl Harness for Held {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Held"
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn steering_mode(&self) -> zuse_protocol::SteeringMode {
        zuse_protocol::SteeringMode::TurnBoundary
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
        let mut finish = self.finish.subscribe();
        lock(&self.prompts).push(request.prompt.clone());
        let started = AgentEvent::SessionStarted {
            harness: HarnessId::Mock,
            model: "mock".into(),
            tools: vec![],
            cwd: request.cwd,
            session_id: "held".into(),
            assistant_message_id: crate::new_id(),
        };
        let done = async move {
            let _controls = controls;
            let _ = finish.recv().await;
            Ok(AgentEvent::Done {
                status: DoneStatus::Completed,
                result: None,
                error: None,
                session_id: Some("held".into()),
            })
        };
        Ok(futures::stream::iter([Ok(started)])
            .chain(futures::stream::once(done))
            .boxed())
    }
}

struct Fixture {
    core: EngineCore,
    held: Arc<Held>,
    costs: Arc<Mutex<Vec<Spent>>>,
    measured: Arc<AtomicU64>,
    _dir: tempfile::TempDir,
}
impl Fixture {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let held = Arc::new(Held {
            finish: tokio::sync::broadcast::channel(16).0,
            prompts: Default::default(),
        });
        let registry = HarnessRegistry::new();
        registry.register(held.clone());
        let core = EngineCore::assemble(
            &dir.path().join("data"),
            Arc::new(registry),
            HarnessId::Mock,
            None,
        )
        .unwrap();
        let costs: Arc<Mutex<Vec<Spent>>> = Default::default();
        let measured = Arc::new(AtomicU64::new(0));
        let (rows, count) = (costs.clone(), measured.clone());
        core.budgets.set_meter(Arc::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
            let rows = lock(&rows).clone();
            Box::pin(async move {
                // Reading the logs takes a moment, so callers overlap.
                tokio::time::sleep(Duration::from_millis(20)).await;
                Ok(rows)
            })
        }));
        let fixture = Self {
            core,
            held,
            costs,
            measured,
            _dir: dir,
        };
        fixture.chat(CHAT);
        fixture
    }
    fn chat(&self, id: &str) {
        self.core
            .workspace
            .create_chat(
                id,
                None,
                Some(&self.core.device_id),
                Some(ChatConfig {
                    plan: false,
                    harness: HarnessId::Mock,
                    model: None,
                    reasoning: None,
                    model_options: Default::default(),
                    sandbox: SandboxLevel::WorkspaceWrite,
                }),
                None,
            )
            .unwrap();
        self.core.workspace.rename_chat(id, "Titled").unwrap();
    }
    fn spend(&self, chat: &str, micros: i64) {
        lock(&self.costs).push(Spent {
            chat: chat.into(),
            at: crate::now_ms(),
            micros: Some(micros),
        });
    }
    async fn budget(&self, dollars: i64, at_limit: AtLimit) -> BudgetStatus {
        self.core
            .budgets
            .update(BudgetsUpdate {
                expected_revision: self.core.budgets.status().revision,
                workspace: Some(Budget {
                    limit_micros: dollars * DOLLAR,
                    at_limit,
                }),
                members: vec![],
            })
            .await
            .unwrap()
    }
    fn send(&self, chat: &str, text: &str) {
        self.core
            .doc_host
            .queue_command(
                chat,
                zuse_doc::SessionCommandPayload::Run {
                    message_id: format!("m-{text}"),
                    request: RunRequest {
                        plan: false,
                        prompt: text.into(),
                        harness: Some(HarnessId::Mock),
                        model: None,
                        reasoning: None,
                        model_options: Default::default(),
                        cwd: "/tmp".into(),
                        sandbox: SandboxLevel::WorkspaceWrite,
                        auto_approve: false,
                        resume: None,
                        attachments: vec![],
                        worktree: None,
                        mcp: None,
                    },
                },
            )
            .unwrap();
    }
    fn prompts(&self) -> Vec<String> {
        lock(&self.held.prompts).clone()
    }
    fn queued(&self, chat: &str) -> Vec<String> {
        let handle = self.core.doc_host.open(chat).unwrap();
        let rows = handle.doc().read_queue().unwrap();
        rows.into_iter().map(|row| row.text).collect()
    }
    async fn until(&self, what: &str, mut done: impl FnMut(&Self) -> bool) {
        for _ in 0..1000 {
            if done(self) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        panic!("timed out waiting for {what}");
    }
    fn finish(&self) {
        let _ = self.held.finish.send(());
    }
    async fn automation(&self, limit: AutomationSpendLimit) -> Automation {
        let project = self._dir.path().join("project");
        std::fs::create_dir_all(&project).unwrap();
        self.core
            .workspace
            .create_space(
                "p",
                &self.core.device_id,
                project.to_str().unwrap(),
                None,
                false,
            )
            .unwrap();
        self.core
            .automations
            .save(AutomationSave {
                id: None,
                expected_revision: None,
                config: AutomationConfig {
                    project_id: "p".into(),
                    name: "Nightly".into(),
                    description: String::new(),
                    enabled: true,
                    triggers: vec![AutomationTrigger::Manual {}],
                    action: AutomationAction::NewSession,
                    session_id: None,
                    intern_id: None,
                    worktree: false,
                    reuse_session: false,
                    prompt: "Check the project".into(),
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
                    spend_limit: Some(limit),
                },
            })
            .await
            .unwrap()
    }
    async fn trigger(&self, automation: &Automation, event: &str) -> AutomationRun {
        self.core
            .automations
            .dispatch(AutomationDispatch {
                automation_id: automation.id.clone(),
                event_id: event.into(),
                source: "manual".into(),
                prompt: String::new(),
                context: Default::default(),
            })
            .await
            .unwrap()
    }
    fn run(&self, automation: &Automation) -> AutomationRun {
        self.core.automations.runs(&automation.id, 1).remove(0)
    }
}

/// Someone who never set a budget is never measured, warned or held up.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_budget_nothing_is_measured_or_held() {
    let f = Fixture::new().await;
    f.spend(CHAT, 1_000_000 * DOLLAR);
    f.send(CHAT, "hello");
    f.until("the turn to start", |f| f.prompts() == ["hello"])
        .await;
    f.finish();
    let status = f.core.budgets.read().await.unwrap();
    assert!(!status.any() && status.notice.is_none() && status.local && status.can_edit);
    assert_eq!(status.workspace.spent_micros, 0);
    assert_eq!(f.measured.load(Ordering::SeqCst), 0);
    f.core.shutdown().await;
}

/// The running turn finishes, the next message waits in its chat, and raising
/// the budget sends it without a restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_used_up_budget_holds_new_turns_until_it_is_raised() {
    let f = Fixture::new().await;
    f.budget(10, AtLimit::Pause).await;
    f.send(CHAT, "first");
    f.until("the first turn", |f| f.prompts() == ["first"])
        .await;

    f.spend(CHAT, 11 * DOLLAR);
    let status = f.core.budgets.read().await.unwrap();
    assert!(status.notice.unwrap().paused);
    assert!(
        f.core.sessions.turn_in_flight(CHAT),
        "the running turn goes on"
    );
    f.finish();
    f.until("the first turn to end", |f| {
        !f.core.sessions.turn_in_flight(CHAT)
    })
    .await;

    f.send(CHAT, "second");
    f.until("the message to wait", |f| f.queued(CHAT) == ["second"])
        .await;
    f.chat("other");
    f.send("other", "third");
    f.until("the other chat to wait", |f| f.queued("other") == ["third"])
        .await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(f.prompts(), ["first"]);
    let queued = f.core.doc_host.open(CHAT).unwrap();
    let id = queued.doc().read_queue().unwrap()[0].id.clone();
    let refused = f.core.doc_host.send_queued_now(CHAT, &id).await;
    let refused = refused.unwrap_err().to_string();
    assert!(refused.contains("$10.00"), "{refused}");
    assert_eq!(f.queued(CHAT), ["second"], "a refused send keeps its place");

    f.budget(20, AtLimit::Pause).await;
    f.until("both messages to go out", |f| f.prompts().len() == 3)
        .await;
    assert!(f.queued(CHAT).is_empty() && f.queued("other").is_empty());
    f.core.shutdown().await;
}

/// Lifting the budget altogether, and one that only notifies, let work go on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_budget_that_only_notifies_never_holds_work() {
    let f = Fixture::new().await;
    f.spend(CHAT, 11 * DOLLAR);
    let status = f.budget(10, AtLimit::Notify).await;
    let notice = status.notice.unwrap();
    assert!(notice.reached && !notice.paused);
    f.send(CHAT, "go");
    f.until("the turn to start", |f| f.prompts() == ["go"])
        .await;
    f.core.shutdown().await;
}

/// The 80% and 100% notices each come up once, however often spend is read,
/// and stay away after a restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_threshold_is_announced_once() {
    let f = Fixture::new().await;
    f.spend(CHAT, 7 * DOLLAR);
    assert!(f.budget(10, AtLimit::Notify).await.notice.is_none());
    f.spend(CHAT, DOLLAR);
    let warning = f.core.budgets.read().await.unwrap().notice.unwrap();
    assert!(!warning.reached);
    f.core.budgets.dismiss(&warning.id).unwrap();
    f.spend(CHAT, DOLLAR);
    assert!(f.core.budgets.read().await.unwrap().notice.is_none());
    f.spend(CHAT, DOLLAR);
    let reached = f.core.budgets.read().await.unwrap().notice.unwrap();
    assert!(reached.reached && reached.id != warning.id);
    f.core.budgets.dismiss(&reached.id).unwrap();
    f.spend(CHAT, 5 * DOLLAR);
    assert!(f.core.budgets.read().await.unwrap().notice.is_none());
    let saved: Saved =
        serde_json::from_slice(&std::fs::read(&f.core.budgets.inner.path).unwrap()).unwrap();
    assert!(saved.status(false, chrono::Utc::now()).notice.is_none());
    f.core.shutdown().await;
}

/// Many turns asking at once each see all spend that landed before they asked.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn turns_racing_the_limit_are_all_measured_against_it() {
    let f = Fixture::new().await;
    f.budget(10, AtLimit::Pause).await;
    f.spend(CHAT, 9 * DOLLAR);
    assert!(f.core.budgets.refusal(CHAT).await.is_none());
    f.spend(CHAT, DOLLAR);
    let before = f.measured.load(Ordering::SeqCst);
    let asked: Vec<_> = (0..32)
        .map(|_| {
            let budgets = f.core.budgets.clone();
            tokio::spawn(async move { budgets.refusal(CHAT).await })
        })
        .collect();
    for refusal in asked {
        assert!(refusal.await.unwrap().is_some());
    }
    assert!(
        f.measured.load(Ordering::SeqCst) - before < 16,
        "callers share a measurement"
    );
    for n in 0..8 {
        let chat = format!("race-{n}");
        f.chat(&chat);
        f.send(&chat, &format!("race {n}"));
    }
    f.until("every message to wait", |f| {
        (0..8).all(|n| f.queued(&format!("race-{n}")).len() == 1)
    })
    .await;
    assert!(f.prompts().is_empty());
    f.core.shutdown().await;
}

/// A new month starts from zero, for this computer's own budget and for a
/// shared one last read before the month turned.
#[test]
fn a_new_month_starts_from_zero() {
    let at = |text: &str| text.parse::<chrono::DateTime<chrono::Utc>>().unwrap();
    let (december, january) = (at("2026-12-31T23:59:59Z"), at("2027-01-01T00:00:00Z"));
    let budget = Budget {
        limit_micros: 10 * DOLLAR,
        at_limit: AtLimit::Pause,
    };
    let mut saved = Saved {
        workspace: Some(budget),
        month: Month {
            name: "2026-12".into(),
            chats: [(CHAT.to_owned(), 12 * DOLLAR)].into(),
            partial: false,
        },
        ..Default::default()
    };
    assert!(saved.status(false, december).blocking().is_some());
    let next = saved.status(false, january);
    assert!(next.blocking().is_none() && next.notice.is_none());
    assert_eq!(
        (next.month.as_str(), next.workspace.spent_micros),
        ("2027-01", 0)
    );

    let mut status = BudgetStatus::empty(december);
    status.local = false;
    status.membership_id = Some("om_me".into());
    status.workspace = BudgetRow::new(BudgetScope::Workspace, None, 40 * DOLLAR, None);
    let mine = |spent| {
        BudgetRow::new(
            BudgetScope::Member,
            Some("om_me".into()),
            spent,
            Some(budget),
        )
    };
    status.members = vec![mine(9 * DOLLAR)];
    saved.shared = Some(Shared {
        status,
        reported_micros: 11 * DOLLAR,
    });
    // One dollar more here than the cloud has counted.
    let live = saved.status(true, december);
    assert_eq!(live.workspace.spent_micros, 41 * DOLLAR);
    assert_eq!(live.blocking().unwrap().scope, BudgetScope::Member);
    let next = saved.status(true, january);
    assert_eq!(next.workspace.spent_micros, 0);
    assert!(next.blocking().is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_that_reaches_its_limit_stops_and_turns_its_automation_off() {
    let f = Fixture::new().await;
    let automation = f
        .automation(AutomationSpendLimit {
            per_run_micros: Some(2 * DOLLAR),
            per_day_micros: None,
        })
        .await;
    f.trigger(&automation, "1").await;
    f.until("the run to start", |f| f.prompts().len() == 1)
        .await;
    f.until("the run to be followed", |f| {
        f.run(&automation).status == AutomationRunStatus::Running
    })
    .await;
    f.spend(&f.run(&automation).chat_id, 3 * DOLLAR);
    f.until("the run to stop", |f| f.run(&automation).status.terminal())
        .await;
    let run = f.run(&automation);
    assert_eq!(run.status, AutomationRunStatus::Cancelled);
    assert_eq!(
        run.error.as_deref(),
        Some("Reached the spend limit of $2.00 a run.")
    );
    assert_eq!(run.spent_micros, Some(3 * DOLLAR));
    assert!(!f.core.sessions.turn_in_flight(&run.chat_id));
    let off = f.core.automations.get(&automation.id).unwrap();
    assert!(!off.config.enabled && off.next_run_at.is_none());
    assert!(off.paused_reason.unwrap().contains("$2.00 a run"));
    f.core.shutdown().await;
}

/// A day's runs add up; the one that would start past the limit never does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_days_runs_share_the_daily_limit() {
    let f = Fixture::new().await;
    let limit = AutomationSpendLimit {
        per_run_micros: None,
        per_day_micros: Some(5 * DOLLAR),
    };
    let automation = f.automation(limit).await;
    for (n, spent) in [(1, 3), (2, 1)] {
        f.trigger(&automation, &n.to_string()).await;
        f.until("the run to start", |f| {
            f.prompts().len() == n && f.run(&automation).status == AutomationRunStatus::Running
        })
        .await;
        f.spend(&f.run(&automation).chat_id, spent * DOLLAR);
        f.finish();
        f.until("the run to end", |f| f.run(&automation).status.terminal())
            .await;
        assert_eq!(f.run(&automation).status, AutomationRunStatus::Completed);
    }
    f.until("both runs to be counted", |f| {
        f.run(&automation).spent_micros == Some(DOLLAR)
    })
    .await;
    // Lowered under what today already cost.
    let mut config = f.core.automations.get(&automation.id).unwrap().config;
    config.spend_limit = Some(AutomationSpendLimit {
        per_day_micros: Some(4 * DOLLAR),
        ..limit
    });
    let automation = f
        .core
        .automations
        .save(AutomationSave {
            id: Some(automation.id.clone()),
            expected_revision: Some(automation.revision),
            config,
        })
        .await
        .unwrap();
    f.trigger(&automation, "3").await;
    f.until("the run to be skipped", |f| {
        f.run(&automation).status == AutomationRunStatus::Skipped
    })
    .await;
    assert_eq!(f.prompts().len(), 2);
    let off = f.core.automations.get(&automation.id).unwrap();
    assert!(!off.config.enabled && off.paused_reason.unwrap().contains("$4.00 a day"));
    f.core.shutdown().await;
}

/// A run never spends what the workspace has no more of, and that alone
/// doesn't turn the automation off: it runs again once the budget allows it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_stops_where_the_workspace_budget_ends() {
    let f = Fixture::new().await;
    f.budget(10, AtLimit::Pause).await;
    let automation = f
        .automation(AutomationSpendLimit {
            per_run_micros: Some(50 * DOLLAR),
            per_day_micros: None,
        })
        .await;
    f.trigger(&automation, "1").await;
    f.until("the run to start", |f| {
        f.prompts().len() == 1 && f.run(&automation).status == AutomationRunStatus::Running
    })
    .await;
    f.spend(&f.run(&automation).chat_id, 10 * DOLLAR);
    f.until("the run to stop", |f| f.run(&automation).status.terminal())
        .await;
    assert!(f.run(&automation).error.unwrap().contains("monthly budget"));
    f.trigger(&automation, "2").await;
    f.until("the next run to be skipped", |f| {
        f.run(&automation).status == AutomationRunStatus::Skipped
    })
    .await;
    assert!(
        f.core
            .automations
            .get(&automation.id)
            .unwrap()
            .config
            .enabled
    );
    f.budget(30, AtLimit::Pause).await;
    f.trigger(&automation, "3").await;
    f.until("work to resume", |f| f.prompts().len() == 2).await;
    f.core.shutdown().await;
}
