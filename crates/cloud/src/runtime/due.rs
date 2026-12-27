//! One statement tells the worker which stages have due work and when the
//! next known work becomes due, so an idle worker neither runs every stage
//! query each tick nor polls at a fixed one-second cadence.
//!
//! Every time here is conservative: it may be earlier than the stage's real
//! claim predicate (the stage then finds nothing and the worker backs off to
//! its busy floor), but it is never later. In-flight attempts are due at
//! their lease expiry, so a crashed attempt is retried exactly when its lease
//! ends. An archived computer is due for deletion at its persisted
//! `machine_delete_due_at` (migration 0050); provider reconciliation passes
//! at their schedule row's `next_run_at` (migration 0053). Work whose readiness is
//! condition-based rather than timed (retirement sweeps) runs on the worker's
//! maintenance and idle safety timers instead.
use super::{RuntimeControl, allocation, deletion, lifecycle, recovery, repair, restore};
use crate::error::ApiError;

/// Earliest due time (epoch ms) per worker stage; `None` means nothing pending.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorkerDue {
    pub allocation: Option<i64>,
    pub lifecycle: Option<i64>,
    pub repair: Option<i64>,
    pub deletion: Option<i64>,
    pub recovery: Option<i64>,
    pub restore: Option<i64>,
    pub task_drain: Option<i64>,
    pub recreation: Option<i64>,
    pub user_images: Option<i64>,
    pub project_cache: Option<i64>,
    /// Archived computers whose retention ended: recovery admission backs
    /// them up and deletes the machine.
    pub archive_retention: Option<i64>,
    /// The provider reconciliation pass (machines, or the daily cost check).
    pub provider_reconciliation: Option<i64>,
    /// What an Intern's thread has to tell its Intern.
    pub intern_reports: Option<i64>,
}

impl WorkerDue {
    /// The earliest known due time across every stage.
    pub fn earliest(&self) -> Option<i64> {
        crate::db::wake::earliest([
            self.allocation,
            self.lifecycle,
            self.repair,
            self.deletion,
            self.recovery,
            self.restore,
            self.task_drain,
            self.recreation,
            self.user_images,
            self.project_cache,
            self.archive_retention,
            self.provider_reconciliation,
            self.intern_reports,
        ])
    }
    fn set(&mut self, source: &str, at: Option<i64>) {
        let slot = match source {
            allocation::JOB_KIND => &mut self.allocation,
            lifecycle::JOB_KIND => &mut self.lifecycle,
            repair::JOB_KIND => &mut self.repair,
            deletion::JOB_KIND => &mut self.deletion,
            recovery::JOB_KIND => &mut self.recovery,
            restore::JOB_KIND => &mut self.restore,
            "task_drain" => &mut self.task_drain,
            "recreation" => &mut self.recreation,
            "user_images" => &mut self.user_images,
            "project_cache" => &mut self.project_cache,
            "archive_retention" => &mut self.archive_retention,
            "provider_reconciliation" => &mut self.provider_reconciliation,
            "intern_reports" => &mut self.intern_reports,
            _ => return,
        };
        *slot = crate::db::wake::earliest([*slot, at]);
    }
}

/// Whether a stage should run this round: its work is due, or the due query
/// failed (then every stage runs, as before this schedule existed).
pub fn should_run(
    due: Option<&WorkerDue>,
    at: impl Fn(&WorkerDue) -> Option<i64>,
    now: i64,
) -> bool {
    match due {
        None => true,
        Some(due) => at(due).is_some_and(|t| t <= now),
    }
}

/// Jobs: claimable when due and unleased (or the lease expired) at the
/// owner's exact generation; exhausted running jobs become due when their
/// lease expires (the claim marks them failed without an owner check).
const JOBS: &str = "SELECT j.kind AS source, min(CASE WHEN j.attempts >= j.max_attempts THEN j.lease_expires_at ELSE GREATEST(j.due_at, COALESCE(j.lease_expires_at, j.due_at)) END)::bigint AS due FROM zuse_rust_jobs j WHERE j.kind = ANY($1) AND j.state IN ('pending','running') AND ((j.state = 'running' AND j.attempts >= j.max_attempts) OR (j.attempts < j.max_attempts AND EXISTS (SELECT 1 FROM zuse_rust_control_owners o WHERE o.resource_kind = 'workspace' AND o.resource_id = j.resource_id AND o.backend = 'rust' AND o.generation = j.resource_generation))) GROUP BY j.kind";
const TASK_DRAINS: &str =
    "SELECT 'task_drain', min(next_attempt_at)::bigint FROM zuse_rust_task_command_drains";
const RECREATIONS: &str = "SELECT 'recreation', min(due_at)::bigint FROM zuse_rust_computer_recreations r WHERE phase NOT IN ('ready','cancelled','attention-required')";
const USER_IMAGES: &str = "SELECT 'user_images', min(GREATEST(next_attempt_at, COALESCE(lease_expires_at, next_attempt_at)))::bigint FROM cloud_machine_images WHERE state IN ('queued','building','cleaning','retiring')";
/// Optional migration 0028. Blocked requests retry at `next_attempt_at`;
/// ones blocked because preparation is disabled wait for maintenance.
const PROJECT_CACHE: &str = "SELECT 'project_cache', LEAST((SELECT min(GREATEST(next_attempt_at, COALESCE(lease_expires_at, next_attempt_at))) FROM zuse_rust_project_preparation_requests WHERE state IN ('queued','resolving') OR (state = 'blocked' AND last_error_code IS DISTINCT FROM 'project_preparation_disabled')), (SELECT min(GREATEST(next_attempt_at, COALESCE(lease_expires_at, next_attempt_at))) FROM zuse_rust_project_cache_operations WHERE state IN ('queued','running','uncertain','cleaning')))::bigint";

const WORKER_JOB_KINDS: [&str; 6] = [
    allocation::JOB_KIND,
    lifecycle::JOB_KIND,
    repair::JOB_KIND,
    deletion::JOB_KIND,
    recovery::JOB_KIND,
    restore::JOB_KIND,
];

fn archive_retention_source() -> String {
    format!(
        "SELECT 'archive_retention', min(w.machine_delete_due_at)::bigint FROM api_cloud_workspaces w WHERE {}",
        recovery::ARCHIVE_RETENTION_DUE
    )
}

fn statement(
    project_cache: bool,
    archive_retention: bool,
    reconciliation: bool,
    intern_reports: bool,
) -> String {
    let mut parts = vec![
        JOBS.to_owned(),
        TASK_DRAINS.to_owned(),
        RECREATIONS.to_owned(),
        USER_IMAGES.to_owned(),
    ];
    if project_cache {
        parts.push(PROJECT_CACHE.to_owned());
    }
    if archive_retention {
        parts.push(archive_retention_source());
    }
    if reconciliation {
        parts.push(super::provider_reconciliation::DUE_SOURCE.to_owned());
    }
    if intern_reports {
        parts.push(super::intern_threads::DUE_SOURCE.to_owned());
    }
    parts.join(" UNION ALL ")
}

impl RuntimeControl {
    /// One round trip: the earliest due time of every worker stage.
    pub async fn worker_due(&self) -> Result<WorkerDue, ApiError> {
        let project_cache = self.project_cache_control.available().await?;
        let archive_retention = self.archive_retention_scheduled().await?;
        let reconciliation = self.provider_reconciliation_scheduled().await?;
        let intern_reports = self.intern_reports_stored().await?;
        static STATEMENTS: [std::sync::OnceLock<String>; 16] =
            [const { std::sync::OnceLock::new() }; 16];
        let slot = usize::from(project_cache)
            | usize::from(archive_retention) << 1
            | usize::from(reconciliation) << 2
            | usize::from(intern_reports) << 3;
        let sql = STATEMENTS[slot].get_or_init(|| {
            statement(
                project_cache,
                archive_retention,
                reconciliation,
                intern_reports,
            )
        });
        let mut query = sqlx::query_as::<_, (String, Option<i64>)>(sql).bind(&WORKER_JOB_KINDS[..]);
        if archive_retention {
            query = query.bind(self.recovery_policy());
        }
        let rows = query.fetch_all(&self.pool).await?;
        let mut due = WorkerDue::default();
        for (source, at) in rows {
            due.set(&source, at);
        }
        Ok(due)
    }
}
