//! What an automation may spend (`AutomationSpendLimit`) and the budgets above
//! it. A run that reaches a limit is stopped like one the user cancels, says
//! why in its history, and turns its automation off until someone raises it.
use super::*;
use crate::budgets::{Budgets, Spent};
use std::time::Duration;
use zuse_protocol::budget::{amount, day_start, dollars};

/// How often running, limited work is measured.
const EVERY: Duration = Duration::from_millis(if cfg!(test) { 20 } else { 4_000 });
const THREAD_SETTLE_MS: i64 = 1_000;

#[derive(Default)]
pub(super) struct Spend {
    budgets: std::sync::OnceLock<Budgets>,
}

impl Automations {
    pub fn set_budgets(&self, budgets: Budgets) {
        let _ = self.inner.spend.budgets.set(budgets);
    }

    async fn costs(&self) -> Option<Arc<Vec<Spent>>> {
        match self.inner.spend.budgets.get()?.costs(EVERY).await {
            Ok(costs) => Some(costs),
            Err(error) => {
                tracing::warn!(%error, "automation spend could not be measured");
                None
            }
        }
    }

    /// Why a queued run must not start: its day is used up, or a budget above
    /// it is. Only the automation's own limit turns it off.
    pub(super) async fn spend_refusal(&self, run: &StoredRun) -> Result<Option<String>> {
        if let Some(limit) = run.config.spend_limit.and_then(|l| l.per_day_micros) {
            let spent = spent_on(
                &self.inner.store.read(),
                &run.view.automation_id,
                crate::now_ms(),
            );
            if spent >= limit {
                let reached = Reached::day(limit, spent);
                self.turn_off(&run.view, &reached)?;
                return Ok(Some(reached.reason()));
            }
        }
        let chat = match run.config.intern_id.as_deref() {
            Some(id) if run.config.action == AutomationAction::Intern => {
                // Starting the run says what is wrong with a missing Intern.
                let Ok(intern) = self.intern(id) else {
                    return Ok(None);
                };
                intern.coordinator_chat_id
            }
            _ => run.view.chat_id.clone(),
        };
        match self.inner.spend.budgets.get() {
            Some(budgets) => Ok(budgets.refusal(&chat).await),
            None => Ok(None),
        }
    }

    /// Record what a limited run has spent so far. Returns `true` once it
    /// reached a limit and is being stopped.
    pub(super) async fn watch_spend(&self, run: &StoredRun) -> Result<bool> {
        let Some(limit) = run.config.spend_limit else {
            return Ok(false);
        };
        let Some((spent, _)) = self.run_spend(run).await else {
            return Ok(false);
        };
        self.record(run, spent, false)?;
        // A budget above the run lets it finish, like any other turn.
        let Some(reached) = self.own_limit(run, limit, spent) else {
            return Ok(false);
        };
        self.inner.store.update(|state| {
            let row = state.run(&run.view.id)?;
            row.view.status = AutomationRunStatus::Cancelling;
            row.stop_reason = Some(reached.reason());
            Ok(())
        })?;
        self.turn_off(&run.view, &reached)?;
        self.inner.notify.notify_one();
        Ok(true)
    }

    /// Count again what ended runs' threads went on to spend.
    pub(super) async fn follow_threads(&self) -> Result<()> {
        let open: Vec<String> = self
            .inner
            .store
            .read()
            .runs
            .iter()
            .filter(|run| run.threads_open)
            .map(|run| run.view.id.clone())
            .collect();
        for id in open {
            self.settle_spend(&id).await?;
        }
        Ok(())
    }

    /// Count what the run spent up to its end. One that finished over its
    /// limit keeps its result; the automation still goes off.
    pub(super) async fn settle_spend(&self, id: &str) -> Result<()> {
        let state = self.inner.store.read();
        let Some(run) = state.runs.iter().find(|r| r.view.id == id) else {
            return Ok(());
        };
        let Some(limit) = run.config.spend_limit else {
            return Ok(());
        };
        if run.view.started_at.is_none() {
            return Ok(());
        }
        let Some((spent, open)) = self.run_spend(run).await else {
            // Its Intern is gone: there is nothing left to follow.
            if run.threads_open && self.intern_turn(run).is_none() {
                self.record(run, run.view.spent_micros.unwrap_or(0), false)?;
            }
            return Ok(());
        };
        self.record(run, spent, open)?;
        if let Some(reached) = self.own_limit(run, limit, spent) {
            self.turn_off(&run.view, &reached)?;
        }
        Ok(())
    }

    /// What the run spent, and whether threads it handed work to may add more.
    async fn run_spend(&self, run: &StoredRun) -> Option<(i64, bool)> {
        let delivered = run.view.started_at?;
        let ended = run.view.finished_at.unwrap_or(i64::MAX);
        let (chat, from, to) = if run.config.action == AutomationAction::Intern {
            let turn = self.intern_turn(run)?;
            (turn.chat, turn.from, turn.to.min(ended))
        } else {
            (run.view.chat_id.clone(), delivered, ended)
        };
        let costs = self.costs().await?;
        let sum = |chat: &str, counts: &dyn Fn(i64) -> bool| {
            costs
                .iter()
                .filter(|c| c.chat == chat && counts(c.at))
                .fold(0, |sum: i64, c| sum.saturating_add(c.micros.unwrap_or(0)))
        };
        let mut spent = sum(&chat, &|at| (from..=to).contains(&at));
        let mut open = false;
        for chat in self.intern_threads(run) {
            // The log of its last turn lands a moment after the turn ends.
            let working = self.inner.sessions.session_status(&chat).is_some_and(|s| {
                self.inner.sessions.turn_in_flight(&chat)
                    || s.running_subagents > 0
                    || !s.background_tasks.is_empty()
                    || s.updated_at.timestamp_millis() > crate::now_ms() - THREAD_SETTLE_MS
            });
            if !working && !costs.iter().any(|c| c.chat == chat && c.at >= from) {
                continue;
            }
            let sent = self.sent_at(&chat);
            let handed = |at: &i64| (from..=to).contains(at);
            // What a thread spends belongs to the message it is working on.
            spent = spent.saturating_add(sum(&chat, &|at| {
                sent.iter().rfind(|sent| **sent <= at).is_some_and(handed)
            }));
            open |= working && sent.last().is_some_and(handed);
        }
        Some((spent, open))
    }

    /// When each message of a chat on this computer was sent.
    fn sent_at(&self, chat: &str) -> Vec<i64> {
        let entries = self
            .inner
            .docs
            .open_local(chat)
            .ok()
            .and_then(|handle| handle.doc().read_entries().ok());
        entries
            .into_iter()
            .flatten()
            .filter(|entry| entry.role == zuse_doc::MessageRole::User)
            .map(|entry| entry.created_at)
            .collect()
    }

    fn record(&self, run: &StoredRun, spent: i64, open: bool) -> Result<()> {
        if run.view.spent_micros == Some(spent) && run.threads_open == open {
            return Ok(());
        }
        self.inner.store.update(|state| {
            let row = state.run(&run.view.id)?;
            row.view.spent_micros = Some(spent);
            row.threads_open = open;
            Ok(())
        })
    }

    fn own_limit(
        &self,
        run: &StoredRun,
        limit: AutomationSpendLimit,
        spent: i64,
    ) -> Option<Reached> {
        if let Some(limit) = limit.per_run_micros.filter(|limit| spent >= *limit) {
            return Some(Reached {
                limit,
                spent,
                every: "run",
            });
        }
        let limit = limit.per_day_micros?;
        let day = spent_on(
            &self.inner.store.read(),
            &run.view.automation_id,
            run.view.started_at.unwrap_or_else(crate::now_ms),
        );
        (day >= limit).then(|| Reached::day(limit, day))
    }

    /// Turn the automation off, unless it was changed since this run began.
    fn turn_off(&self, run: &AutomationRun, reached: &Reached) -> Result<()> {
        self.inner.store.update(|state| {
            let Some(automation) = state.definitions.get_mut(&run.automation_id) else {
                return Ok(());
            };
            if automation.revision != run.revision || !automation.config.enabled {
                return Ok(());
            }
            automation.config.enabled = false;
            automation.revision += 1;
            automation.updated_at = crate::now_ms();
            automation.next_run_at = None;
            automation.paused_reason = Some(reached.paused());
            let cursors = vec![None; automation.config.triggers.len()];
            state.cursors.insert(run.automation_id.clone(), cursors);
            Ok(())
        })
    }
}

/// An automation's own limit, used up.
struct Reached {
    limit: i64,
    spent: i64,
    every: &'static str,
}
impl Reached {
    fn day(limit: i64, spent: i64) -> Self {
        Self {
            limit,
            spent,
            every: "day",
        }
    }
    /// For the run's history, which shows what it spent.
    fn reason(&self) -> String {
        format!(
            "Reached its limit of {} a {}.",
            amount(self.limit),
            self.every
        )
    }
    fn paused(&self) -> String {
        format!(
            "Spent {} and reached its limit of {} a {}. Turn it on to run it again.",
            dollars(self.spent),
            amount(self.limit),
            self.every
        )
    }
}

/// What an automation's runs that started on `at`'s day have spent.
fn spent_on(state: &State, automation: &str, at: i64) -> i64 {
    let day = day_start(at);
    state
        .runs
        .iter()
        .filter(|r| r.view.automation_id == automation)
        .filter(|r| r.view.started_at.is_some_and(|at| day_start(at) == day))
        .fold(0, |sum, r| {
            sum.saturating_add(r.view.spent_micros.unwrap_or(0))
        })
}
