//! The whole engine with a turn the test ends and costs the test writes.
use super::*;
use crate::{EngineCore, HarnessRegistry};
use futures::StreamExt;
use futures::stream::BoxStream;
use std::sync::atomic::AtomicU64;
use zuse_protocol::automation::*;
use zuse_protocol::interns::{InternAction, InternWorker};
use zuse_protocol::{
    AgentEvent, ChatConfig, DoneStatus, HarnessId, Model, ReasoningLevel, RunRequest, SandboxLevel,
};
use zuse_providers::{Harness, HarnessError, RunControls};

const CHAT: &str = "chat-budget";
const DOLLAR: i64 = 1_000_000;
const INTERN: &str = "release";
const WORKER: &str = "worker";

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
        // As when a turn that spent it has ended.
        self.core.budgets.forget();
    }
    fn measured(&self) -> u64 {
        self.measured.load(Ordering::SeqCst)
    }
    /// An Intern whose first turn is over, and one thread it works through.
    async fn intern(&self) -> (String, &'static str) {
        let mut config = crate::interns::tests::config();
        config.home_device_id = self.core.device_id.clone();
        config.worker_device_id = self.core.device_id.clone();
        config.repositories[0].device_id = self.core.device_id.clone();
        self.act("create", InternAction::Create { config });
        let coordinator = self.core.interns.get(INTERN).unwrap().coordinator_chat_id;
        self.chat(WORKER);
        self.act(
            "adopt",
            InternAction::AdoptWorker {
                worker: InternWorker {
                    chat_id: WORKER.into(),
                    device_id: self.core.device_id.clone(),
                    space_id: "repo".into(),
                    objective: "Help".into(),
                    followups: 0,
                    queue_position: None,
                },
            },
        );
        (coordinator, WORKER)
    }
    fn act(&self, id: &str, action: InternAction) {
        self.core
            .interns
            .command(crate::interns::tests::command(INTERN, id, action))
            .unwrap();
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
        self.automation_for(None, limit).await
    }
    async fn automation_for(
        &self,
        intern: Option<&str>,
        limit: AutomationSpendLimit,
    ) -> Automation {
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
                    project_id: intern.map_or("p".into(), |id| format!("zapper:{id}")),
                    name: "Nightly".into(),
                    description: String::new(),
                    enabled: true,
                    triggers: vec![AutomationTrigger::Manual {}],
                    action: if intern.is_some() {
                        AutomationAction::Intern
                    } else {
                        AutomationAction::NewSession
                    },
                    session_id: None,
                    intern_id: intern.map(str::to_owned),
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
    assert!(refused.contains("$10."), "{refused}");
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
    let lifted = f
        .core
        .budgets
        .update(BudgetsUpdate {
            expected_revision: status.revision,
            workspace: None,
            members: vec![],
        })
        .await
        .unwrap();
    assert!(!lifted.any() && lifted.notice.is_none(), "{lifted:?}");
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
    assert_eq!(run.error.as_deref(), Some("Reached its limit of $2 a run."));
    assert_eq!(run.spent_micros, Some(3 * DOLLAR));
    assert!(!f.core.sessions.turn_in_flight(&run.chat_id));
    let off = f.core.automations.get(&automation.id).unwrap();
    assert!(!off.config.enabled && off.next_run_at.is_none());
    let why = off.paused_reason.unwrap();
    assert!(
        why.starts_with("Spent $3.00 and reached its limit of $2 a run."),
        "{why}"
    );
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
    assert!(!off.config.enabled && off.paused_reason.unwrap().contains("$4 a day"));
    f.core.shutdown().await;
}

/// A budget above a run lets it finish, as it does any other turn. The next
/// run waits for the budget, and that alone doesn't turn the automation off.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_finishes_when_only_the_workspace_budget_is_used_up() {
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
    f.until("the run to be counted", |f| {
        f.run(&automation).spent_micros == Some(10 * DOLLAR)
    })
    .await;
    assert!(f.core.budgets.refusal(CHAT).await.is_some());
    assert_eq!(f.run(&automation).status, AutomationRunStatus::Running);
    f.finish();
    f.until("the run to end", |f| f.run(&automation).status.terminal())
        .await;
    assert_eq!(f.run(&automation).status, AutomationRunStatus::Completed);
    f.trigger(&automation, "2").await;
    f.until("the next run to be skipped", |f| {
        f.run(&automation).status == AutomationRunStatus::Skipped
    })
    .await;
    let kept = f.core.automations.get(&automation.id).unwrap();
    assert!(kept.config.enabled);
    f.budget(30, AtLimit::Pause).await;
    f.trigger(&automation, "3").await;
    f.until("work to resume", |f| f.prompts().len() == 2).await;
    f.core.shutdown().await;
}

/// Reading usage walks every agent's logs: one send reads them at most once,
/// and nothing reads them again while no turn could have spent anything.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn usage_is_read_once_a_send_and_not_while_nothing_runs() {
    let f = Fixture::new().await;
    f.budget(10, AtLimit::Pause).await;
    f.core.budgets.refusal(CHAT).await;
    let before = f.measured();
    f.send(CHAT, "first");
    f.until("the turn", |f| f.prompts() == ["first"]).await;
    assert!(f.measured() - before <= 1, "one send, one reading");
    f.spend(CHAT, 11 * DOLLAR);
    f.finish();
    f.until("the turn to end", |f| !f.core.sessions.turn_in_flight(CHAT))
        .await;
    f.send(CHAT, "second");
    f.until("the message to wait", |f| f.queued(CHAT) == ["second"])
        .await;
    // The log of the turn that just ended is read a moment later.
    tokio::time::sleep(SETTLE * 4).await;
    let paused = f.measured();
    for _ in 0..20 {
        f.core.budgets.check().await.unwrap();
        f.core.budgets.costs(Duration::ZERO).await.unwrap();
        assert!(f.core.budgets.refusal(CHAT).await.is_some());
    }
    assert_eq!(f.measured(), paused, "nothing ran, nothing is read");
    f.core.shutdown().await;
}

/// An Intern's run is the turn that carries its event and the work handed
/// over in it: what the Intern was doing before neither counts nor stops.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_interns_run_counts_and_stops_only_its_own_turn() {
    let f = Fixture::new().await;
    let (coordinator, worker) = f.intern().await;
    f.send(&coordinator, "owner work");
    f.until("the owner's turn", |f| f.prompts().len() == 1)
        .await;
    let limit = AutomationSpendLimit {
        per_run_micros: Some(3 * DOLLAR),
        per_day_micros: None,
    };
    let automation = f.automation_for(Some(INTERN), limit).await;
    f.trigger(&automation, "1").await;
    f.until("the run to be handed over", |f| {
        f.run(&automation).status == AutomationRunStatus::Running
    })
    .await;
    f.spend(&coordinator, 9 * DOLLAR);
    tokio::time::sleep(Duration::from_millis(2_500)).await;
    assert_eq!(f.run(&automation).status, AutomationRunStatus::Running);
    assert_eq!(f.run(&automation).spent_micros, None);
    assert!(f.core.sessions.turn_in_flight(&coordinator));

    f.finish();
    f.until("the Intern to start on it", |f| f.prompts().len() == 2)
        .await;
    f.send(worker, "part of it");
    f.until("the thread", |f| f.prompts().len() == 3).await;
    f.spend(&coordinator, DOLLAR);
    f.until("the turn to be counted", |f| {
        f.run(&automation).spent_micros == Some(DOLLAR)
    })
    .await;
    f.spend(worker, 2 * DOLLAR);
    f.until("the run to stop", |f| f.run(&automation).status.terminal())
        .await;
    let run = f.run(&automation);
    assert_eq!(run.error.as_deref(), Some("Reached its limit of $3 a run."));
    assert_eq!(run.spent_micros, Some(3 * DOLLAR));
    f.until("the Intern's turn to stop", |f| {
        !f.core.sessions.turn_in_flight(&coordinator)
    })
    .await;
    assert!(f.core.sessions.turn_in_flight(worker), "threads finish");
    // What the thread goes on to spend still counts.
    f.spend(worker, DOLLAR);
    f.until("the thread to be counted", |f| {
        f.run(&automation).spent_micros == Some(4 * DOLLAR)
    })
    .await;
    f.core.shutdown().await;
}

/// A run whose Intern is gone fails, and the runs after it go on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missing_intern_fails_its_run_and_holds_up_nothing() {
    let f = Fixture::new().await;
    f.intern().await;
    let none = AutomationSpendLimit {
        per_run_micros: None,
        per_day_micros: None,
    };
    let next = f.automation(none).await;
    let mut intern = f.core.interns.get(INTERN).unwrap().config;
    intern
        .repositories
        .push(zuse_protocol::interns::InternRepository {
            device_id: f.core.device_id.clone(),
            space_id: "p".into(),
        });
    f.act("project", InternAction::Configure { config: intern });
    let mut config = next.config.clone();
    config.action = AutomationAction::Intern;
    config.intern_id = Some(INTERN.into());
    let orphan = f
        .core
        .automations
        .save(AutomationSave {
            id: None,
            expected_revision: None,
            config,
        })
        .await
        .unwrap();
    f.act("delete", InternAction::Delete);
    f.trigger(&orphan, "1").await;
    f.trigger(&next, "1").await;
    f.until("the orphan to fail", |f| {
        f.run(&orphan).status == AutomationRunStatus::Failed
    })
    .await;
    f.until("the next run", |f| f.prompts().len() == 1).await;
    f.core.shutdown().await;
}

/// An Intern's day holds its own chat and its threads, nobody else's, and
/// lets them go once raised. Its limit goes when the Intern does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_interns_day_holds_its_chats_until_it_is_raised() {
    let f = Fixture::new().await;
    let (coordinator, worker) = f.intern().await;
    let set = |id: &str, dollars: i64| InternBudgetUpdate {
        intern_id: id.into(),
        per_day_micros: Some(dollars * DOLLAR),
    };
    assert!(f.core.budgets.set_intern(set("nobody", 5)).await.is_err());
    f.spend(worker, 3 * DOLLAR);
    f.spend(&coordinator, 3 * DOLLAR);
    f.spend(CHAT, 50 * DOLLAR);
    let status = f.core.budgets.set_intern(set(INTERN, 5)).await.unwrap();
    assert_eq!(status.interns[0].spent_micros, 6 * DOLLAR);
    assert!(status.interns[0].paused() && status.notice.is_none());
    f.send(&coordinator, "plan");
    f.send(worker, "build");
    f.send(CHAT, "mine");
    f.until("both to wait", |f| {
        f.queued(&coordinator) == ["plan"] && f.queued(worker) == ["build"]
    })
    .await;
    f.until("other work", |f| f.prompts() == ["mine"]).await;
    f.core.budgets.set_intern(set(INTERN, 8)).await.unwrap();
    f.until("both to go out", |f| f.prompts().len() == 3).await;
    f.act("delete", InternAction::Delete);
    f.core.budgets.check().await.unwrap();
    assert!(f.core.budgets.status().interns.is_empty());
    assert!(!f.core.budgets.limits_turns());
    f.core.shutdown().await;
}

/// A shared workspace's first budget starts the count here; from then on this
/// computer reports what it spent and enforces what the cloud answers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_shared_budget_is_reported_to_and_enforced_from_the_cloud() {
    let dir = tempfile::tempdir().unwrap();
    let f = Fixture::new().await;
    let shared = Budgets::open(
        dir.path(),
        true,
        Usage::new(vec![]),
        f.core.workspace.clone(),
        f.core.doc_host.clone(),
        f.core.sessions.clone(),
    )
    .unwrap();
    let rows = f.costs.clone();
    shared.set_meter(Arc::new(move || {
        let rows = lock(&rows).clone();
        Box::pin(async move { Ok(rows) })
    }));
    let limit: Arc<Mutex<Option<i64>>> = Default::default();
    let reports: Arc<Mutex<Vec<i64>>> = Default::default();
    let (set, seen) = (limit.clone(), reports.clone());
    shared.set_exchange(Arc::new(move |method, params| {
        let budget = lock(&set).map(|limit_micros| Budget {
            limit_micros,
            at_limit: AtLimit::Pause,
        });
        let mut status = BudgetStatus::empty(chrono::Utc::now());
        status.local = false;
        status.membership_id = Some("om_me".into());
        // Teammates spent four dollars.
        let mut spent = 4 * DOLLAR;
        if method == methods::CLOUD_BUDGETS_LOCAL_SPEND {
            let here = params["spentMicros"].as_i64().unwrap();
            lock(&seen).push(here);
            spent += here;
        }
        status.workspace = BudgetRow::new(BudgetScope::Workspace, None, spent, budget);
        Box::pin(async move { Ok(serde_json::json!({ "data": status })) })
    }));
    f.spend(CHAT, 7 * DOLLAR);
    shared.check().await.unwrap();
    assert!(!shared.status().any() && lock(&reports).is_empty());
    assert!(shared.refusal(CHAT).await.is_none());

    *lock(&limit) = Some(10 * DOLLAR);
    shared.sync().await.unwrap();
    assert_eq!(shared.status().workspace.spent_micros, 11 * DOLLAR);
    assert!(shared.refusal(CHAT).await.is_some());
    shared.sync().await.unwrap();
    assert_eq!(*lock(&reports), [7 * DOLLAR]);
    assert_eq!(shared.status().workspace.spent_micros, 11 * DOLLAR);

    // A read that a change overtook doesn't bring the old budget back.
    let old = lock(&shared.inner.saved).shared.clone().unwrap().status;
    let mut raised = old.clone();
    raised.revision += 1;
    raised.workspace.limit_micros = Some(20 * DOLLAR);
    shared.keep_shared(raised.clone(), None).unwrap();
    shared.keep_shared(old, None).unwrap();
    shared.publish();
    assert_eq!(shared.status().workspace.limit_micros, Some(20 * DOLLAR));
    raised.revision += 1;
    raised.workspace.limit_micros = Some(10 * DOLLAR);
    shared.keep_shared(raised, None).unwrap();

    // Offline, the last budget read still holds.
    shared.set_exchange(Arc::new(|_, _| {
        Box::pin(async { Err(EngineError::Other("offline".into())) })
    }));
    assert!(shared.sync().await.is_err());
    shared.forget();
    assert!(shared.refusal(CHAT).await.is_some());
    f.core.shutdown().await;
}
