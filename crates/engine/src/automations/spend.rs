//! What an automation may spend (`AutomationSpendLimit`) and the budgets above
//! it. A run that reaches a limit is stopped like one the user cancels, says
//! why in its history, and turns its automation off until someone raises it.
use super::*;
use crate::budgets::{Budgets, Spent};
use std::time::{Duration, Instant};
use zuse_protocol::budget::{day_start, dollars};

/// How often running, limited work is measured.
const EVERY: Duration = Duration::from_millis(if cfg!(test) { 20 } else { 4_000 });

#[derive(Default)]
pub(super) struct Spend {
    budgets: std::sync::OnceLock<Budgets>,
    last: Mutex<Option<(Instant, Arc<Vec<Spent>>)>>,
}

impl Automations {
    pub fn set_budgets(&self, budgets: Budgets) {
        let _ = self.inner.spend.budgets.set(budgets);
    }

    async fn costs(&self, fresh: bool) -> Option<Arc<Vec<Spent>>> {
        let last = || {
            self.inner
                .spend
                .last
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        };
        if !fresh
            && let Some((at, costs)) = last().clone()
            && at.elapsed() < EVERY
        {
            return Some(costs);
        }
        match self.inner.spend.budgets.get()?.costs().await {
            Ok(costs) => {
                let costs = Arc::new(costs);
                *last() = Some((Instant::now(), costs.clone()));
                Some(costs)
            }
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
                let reason = day_reason(limit);
                self.turn_off(&run.view, &reason)?;
                return Ok(Some(reason));
            }
        }
        let chat = match run.config.intern_id.as_deref() {
            Some(id) if run.config.action == AutomationAction::Intern => {
                self.intern(id)?.coordinator_chat_id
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
        let Some(spent) = self.run_spend(run, false).await else {
            return Ok(false);
        };
        self.record(run, spent)?;
        let mut reason = self.own_limit(run, limit, spent);
        let own = reason.is_some();
        // A run with a limit also stops where the budgets above it end.
        if reason.is_none()
            && let Some(budgets) = self.inner.spend.budgets.get()
        {
            reason = budgets.refusal(&run.view.chat_id).await;
        }
        let Some(reason) = reason else {
            return Ok(false);
        };
        self.inner.store.update(|state| {
            let row = state.run(&run.view.id)?;
            row.view.status = AutomationRunStatus::Cancelling;
            row.stop_reason = Some(reason.clone());
            Ok(())
        })?;
        if own {
            self.turn_off(&run.view, &reason)?;
        }
        self.inner.notify.notify_one();
        Ok(true)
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
        let Some(spent) = self.run_spend(run, true).await else {
            return Ok(());
        };
        self.record(run, spent)?;
        if let Some(reason) = self.own_limit(run, limit, spent) {
            self.turn_off(&run.view, &reason)?;
        }
        Ok(())
    }

    async fn run_spend(&self, run: &StoredRun, fresh: bool) -> Option<i64> {
        let since = run.view.started_at?;
        let until = run.view.finished_at.unwrap_or(i64::MAX);
        let costs = self.costs(fresh).await?;
        Some(
            costs
                .iter()
                .filter(|c| c.chat == run.view.chat_id && (since..=until).contains(&c.at))
                .fold(0, |sum: i64, c| sum.saturating_add(c.micros.unwrap_or(0))),
        )
    }

    fn record(&self, run: &StoredRun, spent: i64) -> Result<()> {
        if run.view.spent_micros == Some(spent) {
            return Ok(());
        }
        self.inner.store.update(|state| {
            state.run(&run.view.id)?.view.spent_micros = Some(spent);
            Ok(())
        })
    }

    fn own_limit(
        &self,
        run: &StoredRun,
        limit: AutomationSpendLimit,
        spent: i64,
    ) -> Option<String> {
        if let Some(limit) = limit.per_run_micros.filter(|limit| spent >= *limit) {
            return Some(format!(
                "Reached the spend limit of {} a run.",
                dollars(limit)
            ));
        }
        let limit = limit.per_day_micros?;
        let day = spent_on(
            &self.inner.store.read(),
            &run.view.automation_id,
            run.view.started_at.unwrap_or_else(crate::now_ms),
        );
        (day >= limit).then(|| day_reason(limit))
    }

    /// Turn the automation off, unless it was changed since this run began.
    fn turn_off(&self, run: &AutomationRun, reason: &str) -> Result<()> {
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
            automation.paused_reason = Some(format!("{reason} Turn it on to run it again."));
            let cursors = vec![None; automation.config.triggers.len()];
            state.cursors.insert(run.automation_id.clone(), cursors);
            Ok(())
        })
    }
}

fn day_reason(limit: i64) -> String {
    format!("Reached the spend limit of {} a day.", dollars(limit))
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
