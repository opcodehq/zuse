//! Carries out what the computer controller decided ([`crate::computer`]).
//!
//! Each turn does one thing, with two leases: the controller's on the
//! computer, and the job's on the operation. Starting or replacing an
//! operation happens in one transaction that first checks, under the
//! workspace lock, that the decision still stands.
use super::*;
use crate::{
    computer::{Controller, Doing, Hand, OUT_OF_MEMORY, Outcome, Switch, Turn, of_facts},
    jobs,
    providers::registry::Registry,
};
use std::time::Duration;
use zuse_protocol::computer_control::{Cause, Facts};

const KINDS: [&str; 6] = [
    lifecycle::JOB_KIND,
    allocation::JOB_KIND,
    restore::JOB_KIND,
    recovery::JOB_KIND,
    deletion::JOB_KIND,
    repair::JOB_KIND,
];
/// How long a hand may hold a job: the lease the older workers take too.
const JOB_LEASE_MS: i64 = 120_000;
/// Computers one worker works on at the same time. One slow provider call
/// must not hold up the others' wakes.
const WORKERS: usize = 8;
/// Without a kick, how often due computers are looked for.
const LOOK: Duration = Duration::from_secs(1);
/// How often the switch is read.
const SWITCH_EVERY: Duration = Duration::from_secs(5);
const OVERDUE_EVERY_MS: i64 = 60_000;
/// A computer in controller mode this long past its due time is an error.
const LATE_MS: i64 = 5 * 60_000;
/// Before a task that ended by itself is started again.
const RESTART_AFTER: Duration = Duration::from_secs(1);
/// Between two looks at a call whose outcome is unknown.
const UNKNOWN_LOOK_MS: i64 = 5_000;
/// Backing up an archived computer that may not be backed up here: not a
/// failure, looked at again after this.
const NOT_ALLOWED_RETRY_MS: i64 = 6 * 60 * 60_000;

/// The provider adapter for a job. A trait only so that tests can answer.
#[async_trait::async_trait]
pub(super) trait Adapters: Send + Sync {
    async fn adapter(
        &self,
        runtime: &RuntimeControl,
        job: &jobs::Job,
    ) -> Result<provider::RuntimeProvider, ApiError>;
    /// The adapter for a computer without a job.
    async fn guest(
        &self,
        runtime: &RuntimeControl,
        workspace: &str,
    ) -> Result<provider::RuntimeProvider, ApiError>;
}
#[async_trait::async_trait]
impl Adapters for Registry {
    async fn adapter(
        &self,
        runtime: &RuntimeControl,
        job: &jobs::Job,
    ) -> Result<provider::RuntimeProvider, ApiError> {
        runtime.provider_for_job(self, job).await
    }
    async fn guest(
        &self,
        runtime: &RuntimeControl,
        workspace: &str,
    ) -> Result<provider::RuntimeProvider, ApiError> {
        runtime.provider_for_workspace(self, workspace).await
    }
}

async fn controller_on(controller: &Controller) -> Result<bool, ApiError> {
    Ok(controller.installed().await? && controller.switch().await? == Switch::On)
}
/// Lost a race for the computer or its operation: nothing failed.
fn overtaken(code: &str) -> bool {
    matches!(
        code,
        "cloud_lifecycle_fenced"
            | "workspace_runtime_fenced"
            | "cloud_workspace_effects_busy"
            | ROW_LOCK_BUSY
    )
}

/// Runs a task that must not end, and starts it again when it does: a panic
/// over one computer must not leave the others without a controller. Dropping
/// this stops the task.
pub async fn supervised<F>(name: &'static str, start: impl Fn() -> F)
where
    F: Future<Output = ()> + Send + 'static,
{
    loop {
        let mut task = tokio::task::JoinSet::new();
        task.spawn(start());
        let ended = task.join_next().await;
        tracing::error!(name, ?ended, "A controller task ended; starting it again");
        tokio::time::sleep(RESTART_AFTER).await;
    }
}

impl RuntimeControl {
    /// Runs the computers in `controller` mode until the worker stops.
    pub async fn run_controller(
        self: Arc<Self>,
        registry: Arc<Registry>,
        kick: Arc<tokio::sync::Notify>,
        clock: fn() -> i64,
    ) {
        let mut workers = tokio::task::JoinSet::new();
        let (on, switched) = tokio::sync::watch::channel(false);
        for _ in 0..WORKERS {
            let (runtime, registry, kick) = (self.clone(), registry.clone(), kick.clone());
            let switched = switched.clone();
            workers.spawn(supervised("computer-controller-worker", move || {
                runtime.clone().controller_worker(
                    registry.clone(),
                    kick.clone(),
                    switched.clone(),
                    clock,
                )
            }));
        }
        let controller = self.computer_controller();
        let mut overdue_at = clock() + OVERDUE_EVERY_MS;
        loop {
            // Off, this one read is all that happens.
            let running = controller_on(&controller).await.unwrap_or_else(|error| {
                tracing::warn!(code = error.code, "Computer controller switch not read");
                *on.borrow()
            });
            on.send_if_modified(|on| std::mem::replace(on, running) != running);
            tokio::time::sleep(SWITCH_EVERY).await;
            if !running || clock() < overdue_at {
                continue;
            }
            overdue_at = clock() + OVERDUE_EVERY_MS;
            if let Err(error) = self.watch_controlled(&controller, clock()).await {
                tracing::warn!(code = error.code, "Controlled computers not watched");
            }
        }
    }

    async fn controller_worker(
        self: Arc<Self>,
        registry: Arc<Registry>,
        kick: Arc<tokio::sync::Notify>,
        mut switched: tokio::sync::watch::Receiver<bool>,
        clock: fn() -> i64,
    ) {
        let controller = self.computer_controller();
        loop {
            if switched.wait_for(|on| *on).await.is_err() {
                return;
            }
            match self.controller_once(&controller, &*registry, clock).await {
                Ok(true) => continue,
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(code = error.code, "Computer controller deferred");
                }
            }
            tokio::select! {
                () = kick.notified() => {}
                () = tokio::time::sleep(LOOK) => {}
            }
        }
    }

    /// Reports what the older code's safety nets no longer see: computers
    /// nobody decides on, and machines that run though they should sleep.
    pub(super) async fn watch_controlled(
        &self,
        controller: &Controller,
        now: i64,
    ) -> Result<(), ApiError> {
        let overdue = controller.overdue(LATE_MS, now).await?;
        let running = controller.left_running(now).await?;
        for (kind, found, summary, details) in [
            (
                "computer-controller:overdue",
                overdue > 0,
                "Computers in controller mode are not looked at",
                serde_json::json!({ "computers": overdue }),
            ),
            (
                "computer-controller:left-running",
                !running.is_empty(),
                "Machines still run an hour after they should have slept",
                serde_json::json!({ "computers": running }),
            ),
        ] {
            if found {
                tracing::error!(kind, %details, summary);
                self.record_alert(kind, "computers", summary, details, now)
                    .await?;
            } else {
                sqlx::query("UPDATE zuse_rust_operator_alerts SET resolved_at=$2 WHERE kind=$1 AND resolved_at IS NULL")
                    .bind(kind).bind(now).execute(&self.pool).await?;
            }
        }
        Ok(())
    }
    /// Controlled computers nobody decides on, for the readiness answer: it
    /// also tells when no worker is left to raise the alarm.
    pub async fn computers_overdue(&self, now: i64) -> Result<i64, ApiError> {
        let controller = self.computer_controller();
        if !controller_on(&controller).await? {
            return Ok(0);
        }
        controller.overdue(LATE_MS, now).await
    }

    /// One turn for one computer that is due. `false`: none is.
    pub(super) async fn controller_once(
        &self,
        controller: &Controller,
        adapters: &dyn Adapters,
        clock: fn() -> i64,
    ) -> Result<bool, ApiError> {
        if !controller.installed().await? {
            return Ok(false);
        }
        let Some(turn) = controller.take(clock()).await? else {
            return Ok(false);
        };
        let result = self.holding(controller, adapters, &turn, clock).await;
        let outcome = result.unwrap_or_else(|error| {
            if overtaken(error.code) {
                Outcome::Void
            } else {
                Outcome::Failed(error.code.to_owned())
            }
        });
        if turn.hand != Hand::Rest {
            tracing::debug!(
                computer = turn.computer(),
                epoch = turn.epoch(),
                hand = ?turn.hand,
                doing = ?turn.doing,
                because = ?turn.decision.because,
                ?outcome,
                "Computer controller turn"
            );
        }
        controller.finish(turn, outcome, clock()).await?;
        Ok(true)
    }

    /// Carries the turn out and keeps its lease meanwhile.
    async fn holding(
        &self,
        controller: &Controller,
        adapters: &dyn Adapters,
        turn: &Turn,
        clock: fn() -> i64,
    ) -> Result<Outcome, ApiError> {
        let work = self.carry_out(controller, adapters, turn, clock);
        tokio::pin!(work);
        loop {
            tokio::select! {
                result = &mut work => return result,
                () = tokio::time::sleep(Duration::from_secs(20)) => {
                    // A lost lease does not stop a provider call half way;
                    // the job's own lease keeps others off the operation.
                    if !controller.renew(turn, clock()).await.unwrap_or(false) {
                        tracing::debug!(computer = turn.computer(), "Computer lease not renewed");
                    }
                }
            }
        }
    }

    async fn carry_out(
        &self,
        controller: &Controller,
        adapters: &dyn Adapters,
        turn: &Turn,
        clock: fn() -> i64,
    ) -> Result<Outcome, ApiError> {
        if !turn.marked {
            return Ok(Outcome::Void);
        }
        match turn.hand {
            Hand::Rest => Ok(Outcome::Idle(turn.decision.check_at)),
            Hand::Continue => self.continue_operation(adapters, turn, clock).await,
            Hand::Capture => {
                if self
                    .begin_recovery_by(turn.computer(), clock(), true)
                    .await?
                    .is_none()
                {
                    return Ok(Outcome::Idle(clock() + NOT_ALLOWED_RETRY_MS));
                }
                Ok(Outcome::Moved)
            }
            // The runtime is gone. The supervisor starts a killed one again by
            // itself, three times in ten minutes; whoever starts it after that
            // has to ask first why it ended.
            Hand::Repair if self.out_of_memory(adapters, turn).await => Ok(Outcome::OutOfMemory),
            _ => self.change_operation(controller, turn, clock()).await,
        }
    }

    /// Whether the runtime ended for lack of memory, as its supervisor tells.
    /// No answer is no reason to leave the computer down.
    async fn out_of_memory(&self, adapters: &dyn Adapters, turn: &Turn) -> bool {
        let asked = async {
            let machine: Option<(Option<String>, i64)> = sqlx::query_as("SELECT provider_sandbox_id,COALESCE((request_config->>'runtimeGeneration')::bigint,1) FROM api_cloud_workspaces WHERE workspace_id=$1")
                .bind(turn.computer()).fetch_optional(&self.pool).await?;
            let Some((Some(machine), generation)) = machine else {
                return Ok(None);
            };
            let adapter = adapters.guest(self, turn.computer()).await?;
            let request = serde_json::json!({ "version": 1, "action": "facts" });
            let answer = repair::RepairProvider::rpc(&adapter, &machine, &request)
                .await
                .map_err(|_| ApiError::unavailable("computer_facts_unavailable"))?;
            let facts: Facts = serde_json::from_value(answer)
                .map_err(|_| ApiError::unavailable("computer_facts_unreadable"))?;
            Ok::<_, ApiError>(
                (i64::try_from(facts.generation) == Ok(generation)).then(|| of_facts(&facts)),
            )
        };
        match asked.await {
            Ok(cause) => {
                tracing::info!(
                    computer = turn.computer(),
                    ?cause,
                    "Why the runtime is not running"
                );
                cause.flatten() == Some(Cause::OutOfMemory)
            }
            Err(error) => {
                tracing::info!(
                    computer = turn.computer(),
                    code = error.code,
                    "The supervisor did not say why the runtime ended"
                );
                false
            }
        }
    }

    /// Starts, replaces or resets the operation, if the decision still stands.
    async fn change_operation(
        &self,
        controller: &Controller,
        turn: &Turn,
        now: i64,
    ) -> Result<Outcome, ApiError> {
        let id = turn.computer();
        let mut tx = self.pool.begin().await?;
        let (row, generation, _) = locked_workspace(&mut tx, id).await?;
        if !controller.confirm(&mut tx, turn, now).await? {
            return Ok(Outcome::Void);
        }
        let config = &row["request_config"];
        let operation = config["rustLifecycleOperation"]["id"].as_str();
        let step = format!("controller:{}", turn.epoch());
        match turn.hand {
            Hand::Sleep(None) => {
                // Asks a runtime that can answer to park or stop first.
                lifecycle::backstop::force_sleep_tx(
                    &mut tx,
                    &row,
                    generation,
                    now,
                    "rustControllerSleep",
                )
                .await?
                .ok_or_else(|| ApiError::conflict("cloud_retained_storage_missing"))?;
            }
            Hand::Sleep(Some(cause)) => {
                let code: Option<String> = sqlx::query_scalar("SELECT last_error_code FROM zuse_rust_jobs WHERE resource_id=$1 AND payload->>'operationId'=$2 AND last_error_code IS NOT NULL ORDER BY updated_at DESC LIMIT 1")
                    .bind(id).bind(operation).fetch_optional(&mut *tx).await?;
                sqlx::query("UPDATE zuse_rust_jobs SET state='failed',last_error_code=COALESCE(last_error_code,'cloud_lifecycle_timed_out'),lease_token=NULL,lease_expires_at=NULL,updated_at=$3 WHERE resource_id=$1 AND payload->>'operationId'=$2 AND state IN ('pending','running')")
                    .bind(id).bind(operation).bind(now).execute(&mut *tx).await?;
                let code = match cause {
                    Cause::OutOfMemory => OUT_OF_MEMORY.to_owned(),
                    _ => code.unwrap_or_else(|| "cloud_lifecycle_timed_out".to_owned()),
                };
                if turn.doing == Doing::Nothing {
                    // The turn its dead runtime was in waits for a review.
                    lifecycle::backstop::settle_lost_turns_tx(&mut tx, &row, now).await?;
                }
                tracing::warn!(
                    computer = id,
                    ?cause,
                    code,
                    "Computer could not be brought up; putting it to sleep"
                );
                if code == lifecycle::MACHINE_MISSING {
                    tx.commit().await?;
                    self.settle_missing_machine(id, operation, now).await?;
                    return Ok(Outcome::Moved);
                }
                let resume =
                    operation.filter(|_| config["rustLifecycleOperation"]["action"] == "resume");
                // Without a wake of its own the step stands for it, so that
                // the reason stays with the computer.
                let resume = resume.or((turn.doing == Doing::Nothing).then_some(step.as_str()));
                lifecycle::settle_to_sleep(
                    &mut tx,
                    &row,
                    generation,
                    resume,
                    &format!("resume-failed:{step}"),
                    &code,
                    now,
                )
                .await?;
            }
            Hand::Wake => {
                self.start_task_wake_tx(&mut tx, &row, &step, now).await?;
            }
            Hand::Repair => {
                self.start_runtime_repair_tx(
                    &mut tx,
                    &row,
                    generation,
                    "computer-controller",
                    &step,
                    now,
                )
                .await?;
            }
            Hand::Again => {
                // The next step inspects the machine before it asks again.
                sqlx::query("UPDATE zuse_rust_lifecycle_operations SET provider_effects=provider_effects-'wake'-'sleep',updated_at=GREATEST(updated_at+1,$2) WHERE operation_id=$1")
                    .bind(operation).bind(now).execute(&mut *tx).await?;
                sqlx::query("UPDATE zuse_rust_jobs SET due_at=$3 WHERE resource_id=$1 AND payload->>'operationId'=$2 AND state='pending'")
                    .bind(id).bind(operation).bind(now).execute(&mut *tx).await?;
            }
            Hand::Rest | Hand::Continue | Hand::Capture => return Ok(Outcome::Void),
        }
        tx.commit().await?;
        lifecycle::wakeup::send();
        Ok(Outcome::Moved)
    }

    /// One step of the operation in progress, by the code that knows it.
    async fn continue_operation(
        &self,
        adapters: &dyn Adapters,
        turn: &Turn,
        clock: fn() -> i64,
    ) -> Result<Outcome, ApiError> {
        let id = turn.computer();
        let now = clock();
        // These operations bound their own tries and report their own end.
        let own = matches!(
            turn.doing,
            Doing::Rebuilding
                | Doing::Repairing
                | Doing::Archiving
                | Doing::Removing
                | Doing::Creating
        );
        let mut recreation_due = None;
        if turn.doing == Doing::Rebuilding {
            let due: Option<(String, i64)> = sqlx::query_as("SELECT operation_id,due_at FROM zuse_rust_computer_recreations WHERE workspace_id=$1 AND phase NOT IN ('ready','cancelled','attention-required') ORDER BY created_at DESC LIMIT 1")
                .bind(id).fetch_optional(&self.pool).await?;
            if let Some((operation, at)) = due {
                if at <= now {
                    if let Err(error) = self.recreation_step(&operation, now, true).await {
                        self.recreation_attention(&operation, error.code, now)
                            .await?;
                    }
                    return Ok(Outcome::Moved);
                }
                recreation_due = Some(at);
            }
        }
        let Some(job) = jobs::claim_for(&self.pool, &KINDS, id, own, now, JOB_LEASE_MS).await?
        else {
            let next = jobs::next_due(&self.pool, &KINDS, id).await?;
            let at = [next, recreation_due]
                .into_iter()
                .flatten()
                .min()
                .unwrap_or(turn.decision.check_at);
            // Something claimable a moment ago may be another worker's now.
            return Ok(Outcome::Idle(at.max(now + 250)));
        };
        let adapter = match adapters.adapter(self, &job).await {
            Ok(adapter) => adapter,
            Err(error) => {
                jobs::release(&self.pool, &job, clock(), error.code).await?;
                return Err(error);
            }
        };
        if own || job.kind != lifecycle::JOB_KIND {
            let done = match job.kind.as_str() {
                lifecycle::JOB_KIND => self.lifecycle_claimed(&adapter, &job, now).await,
                allocation::JOB_KIND => self.allocation_claimed(&adapter, &job, now).await,
                restore::JOB_KIND => self.restore_run_job(&adapter, &job, now).await.map(drop),
                recovery::JOB_KIND => self.recovery_run_job(&adapter, &job, now).await.map(drop),
                deletion::JOB_KIND => self.delete_claimed(&adapter, &job, now).await,
                _ => self.repair_claimed(&adapter, &job, now).await,
            };
            if let Err(error) = done {
                tracing::info!(
                    computer = id,
                    kind = job.kind,
                    code = error.code,
                    "Computer operation step failed; it tries again by itself"
                );
            }
            return Ok(Outcome::Moved);
        }
        let result = self.lifecycle_step(&adapter, &job, now).await;
        self.keep_launch_rollback(&job).await;
        if let Err(error) = &result {
            // When to try again, and when to stop, is the controller's word.
            jobs::release(&self.pool, &job, clock(), error.code).await?;
            if !overtaken(error.code) {
                if let Err(stored) = launch_report::persist(&self.pool, id).await {
                    tracing::debug!(%stored, "launch_report_not_stored");
                }
                self.show_lifecycle_error(&job, error.code).await?;
            }
        }
        // What came of the call is not known. The step stays in progress, and
        // only a look taken after the call has settled judges it.
        if result
            .as_ref()
            .is_err_and(|error| error.code == "cloud_provider_outcome_unknown")
        {
            return Ok(Outcome::Idle(clock() + UNKNOWN_LOOK_MS));
        }
        result.map(|()| Outcome::Moved)
    }
}

#[cfg(test)]
mod tests;
