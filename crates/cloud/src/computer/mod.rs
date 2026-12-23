//! One controller per cloud computer: what we want, what we last saw, and at
//! most one step at a time to close the gap.
//!
//! ```text
//! message / pause / archive / delete ─ intend ─▶ record ◀─ observe ─ facts
//!                                                  │
//!                                     claim (lease + epoch)
//!                                                  ▼
//!                               step(desired, observed, now) ─▶ Decision
//! ```
//! Design and phases: `internal-docs/foundation/one-computer-controller.md`.
//!
//! [`Mode`] says who runs a computer. In `shadow` ([`Controller::shadow_once`])
//! this module reads the older code's rows, decides, and stores where the two
//! differ; it does nothing to the computer. `zuse_rust_computer_rollout` and
//! [`Switch`] choose the mode.
use crate::error::ApiError;
use sqlx::{PgConnection, PgPool, Postgres, Row as _, Transaction};

mod cause;
#[cfg(test)]
mod cycle_tests;
mod deadlines;
mod holds;
mod legacy;
mod policy;
mod record;
#[cfg(test)]
mod replay_tests;
mod rollout;
mod shadow;
#[cfg(test)]
mod shadow_tests;
mod step;
#[cfg(test)]
mod store_tests;
mod takeover;
#[cfg(test)]
mod tests;

pub(crate) use cause::{OUT_OF_MEMORY, of_facts};
pub use holds::{Hold, HoldReason, Limits, Span, Work, holds};
pub(crate) use legacy::Doing;
use record::Record;
pub use record::{
    Desired, Effect, Fact, Failure, GuestAbility, InProgress, Machine, Millis, Observed, Presence,
    Runtime, Seen, Sha256, Sighting, Source, Step, StepKind, Storage, Subject, SwapSafety, Version,
};
#[cfg(test)]
pub(crate) use replay_tests::merge;
pub use rollout::{Difference, Moved, Report, Scope, Switch};
pub(crate) use step::standing_order;
pub use step::{Because, Decision, step};
pub(crate) use takeover::{Hand, Outcome, Turn};
pub use takeover::{MARKER, controlled};

pub const MIGRATION: &str = include_str!("../../migrations/0115_computers.sql");

/// The workspace a computer belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComputerId(pub String);

/// What someone wants from a computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Intent {
    NeedAwake {
        reason: AwakeReason,
    },
    WantAsleep {
        reason: AsleepReason,
    },
    WantArchived,
    WantDeleted,
    /// Move it onto this base.
    WantBase {
        release: String,
    },
    /// A message needs a newer runtime.
    WantUpdateNow,
    /// The user asked to try again.
    Retry,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AwakeReason {
    Message,
    User,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AsleepReason {
    User,
    Credit,
    QuietLimit,
}
impl Intent {
    fn reason(&self) -> &'static str {
        match self {
            Self::NeedAwake {
                reason: AwakeReason::Message,
            } => "message",
            Self::NeedAwake {
                reason: AwakeReason::User,
            }
            | Self::WantAsleep {
                reason: AsleepReason::User,
            } => "user",
            Self::WantAsleep {
                reason: AsleepReason::Credit,
            } => "credit",
            Self::WantAsleep {
                reason: AsleepReason::QuietLimit,
            } => "quiet-limit",
            Self::WantArchived => "archive",
            Self::WantDeleted => "delete",
            Self::WantBase { .. } => "new-base",
            Self::WantUpdateNow => "update",
            Self::Retry => "retry",
        }
    }
}
/// An intent was written. `revision` rises with each one that changed what is
/// wanted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Accepted {
    pub revision: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// The older code runs this computer.
    Legacy,
    /// The older code runs it, and this module says what it would do.
    Shadow,
    Controller,
}
/// What the controller knows about a computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComputerView {
    pub mode: Mode,
    pub generation: i64,
    pub desired: Desired,
    pub reason: String,
    pub revision: i64,
    pub observed: Observed,
}
/// One computer was claimed and decided on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Advanced {
    pub computer: ComputerId,
    pub epoch: i64,
    pub decision: Decision,
}

const COLUMNS: &str = "mode,generation,desired_presence,desired_reason,desired_revision,desired_base,awake_until,observed,step,failure";

fn missing() -> ApiError {
    ApiError::not_found("computer_not_found")
}
fn unreadable<E: 'static>() -> impl FnOnce(E) -> ApiError {
    ApiError::unavailable_because("computer_record_unreadable")
}
fn word<T: serde::Serialize>(value: &T) -> Result<String, ApiError> {
    match serde_json::to_value(value).map_err(unreadable())? {
        serde_json::Value::String(word) => Ok(word),
        _ => Err(ApiError::unavailable("computer_record_unreadable")),
    }
}
fn read(row: &sqlx::postgres::PgRow) -> Result<ComputerView, ApiError> {
    use serde_json::{Value, from_value};
    let mut observed: Observed = from_value(row.try_get("observed")?).map_err(unreadable())?;
    let json = |name| row.try_get::<Option<Value>, _>(name);
    observed.in_progress = json("step")?
        .map(from_value)
        .transpose()
        .map_err(unreadable())?;
    observed.failure = json("failure")?
        .map(from_value)
        .transpose()
        .map_err(unreadable())?;
    Ok(ComputerView {
        mode: match row.try_get::<&str, _>("mode")? {
            "shadow" => Mode::Shadow,
            "controller" => Mode::Controller,
            _ => Mode::Legacy,
        },
        generation: row.try_get("generation")?,
        desired: Desired {
            presence: from_value(row.try_get::<String, _>("desired_presence")?.into())
                .map_err(unreadable())?,
            awake_until: row
                .try_get::<Option<Millis>, _>("awake_until")?
                .unwrap_or_default(),
            base: row.try_get("desired_base")?,
            keep_until: 0,
        },
        reason: row.try_get("desired_reason")?,
        revision: row.try_get("desired_revision")?,
        observed,
    })
}
/// Reads the record and locks its row until the caller's transaction ends.
async fn lock_record(
    tx: &mut Transaction<'_, Postgres>,
    computer: &ComputerId,
) -> Result<Option<ComputerView>, ApiError> {
    sqlx::query(&format!(
        "SELECT {COLUMNS} FROM zuse_rust_computers WHERE workspace_id=$1 FOR UPDATE"
    ))
    .bind(&computer.0)
    .fetch_optional(&mut **tx)
    .await?
    .as_ref()
    .map(read)
    .transpose()
}
/// Writes what changed and makes the computer due.
async fn save(
    tx: &mut Transaction<'_, Postgres>,
    computer: &ComputerId,
    record: &Record,
    now: Millis,
) -> Result<(), ApiError> {
    let json = |value: Result<serde_json::Value, _>| value.map_err(unreadable());
    let step = record.observed.in_progress.as_ref();
    let failure = record.observed.failure.as_ref();
    sqlx::query("UPDATE zuse_rust_computers SET desired_presence=$2,desired_base=$3,awake_until=$4,observed=$5,step=$6,failure=$7,due_at=LEAST(due_at,$8),updated_at=GREATEST(updated_at+1,$8) WHERE workspace_id=$1")
        .bind(&computer.0)
        .bind(word(&record.desired.presence)?)
        .bind(&record.desired.base)
        .bind(record.desired.awake_until)
        .bind(json(serde_json::to_value(&record.observed))?)
        .bind(step.map(serde_json::to_value).map(json).transpose()?)
        .bind(failure.map(serde_json::to_value).map(json).transpose()?)
        .bind(now)
        .execute(&mut **tx)
        .await?;
    Ok(())
}
impl From<ComputerView> for Record {
    fn from(view: ComputerView) -> Self {
        Self {
            generation: view.generation,
            desired: view.desired,
            observed: view.observed,
        }
    }
}

/// Writes an intent in the caller's transaction. Never does I/O elsewhere.
/// The caller already holds the workspace row, so locks keep their order:
/// control owner, workspace, computer.
pub async fn intend(
    tx: &mut Transaction<'_, Postgres>,
    computer: &ComputerId,
    intent: Intent,
    now: Millis,
) -> Result<Accepted, ApiError> {
    let view = lock_record(tx, computer).await?.ok_or_else(missing)?;
    let revision = view.revision;
    let mut record = Record::from(view);
    let before = record.desired.clone();
    if !record.intend(&intent, now) {
        return Err(ApiError::conflict("computer_deleted"));
    }
    save(tx, computer, &record, now).await?;
    let changed = i64::from(record.desired != before);
    sqlx::query("UPDATE zuse_rust_computers SET desired_reason=$2,desired_revision=desired_revision+$3,update_urgency=CASE WHEN $4 THEN 'now' ELSE update_urgency END WHERE workspace_id=$1")
        .bind(&computer.0)
        .bind(intent.reason())
        .bind(changed)
        .bind(intent == Intent::WantUpdateNow)
        .execute(&mut **tx)
        .await?;
    Ok(Accepted {
        revision: revision + changed,
    })
}

/// Records something that was seen. Never chooses an action. A fact about an
/// earlier life of the computer changes nothing.
pub async fn observe(
    tx: &mut Transaction<'_, Postgres>,
    computer: &ComputerId,
    fact: Fact,
    now: Millis,
) -> Result<(), ApiError> {
    let view = lock_record(tx, computer).await?.ok_or_else(missing)?;
    if fact.generation != view.generation {
        return Ok(());
    }
    let mut record = Record::from(view);
    record.saw(fact, now);
    save(tx, computer, &record, now).await
}

pub async fn view(
    conn: &mut PgConnection,
    computer: &ComputerId,
) -> Result<ComputerView, ApiError> {
    let row = sqlx::query(&format!(
        "SELECT {COLUMNS} FROM zuse_rust_computers WHERE workspace_id=$1"
    ))
    .bind(&computer.0)
    .fetch_optional(conn)
    .await?
    .ok_or_else(missing)?;
    read(&row)
}

/// Decides for one computer at a time. Any number may run: a lease lets one
/// of them have a computer, and its epoch dates what it writes.
#[derive(Clone)]
pub struct Controller {
    pool: PgPool,
    /// How long a computer without work stays awake.
    idle_ms: Millis,
}
impl Controller {
    pub fn new(pool: PgPool) -> Self {
        Self {
            pool,
            idle_ms: 10 * 60 * 1000,
        }
    }
    pub fn with_idle(mut self, idle_ms: Millis) -> Self {
        self.idle_ms = idle_ms;
        self
    }
    /// Claims one due computer and decides its next step. Phase 1: only
    /// computers in shadow mode, and the step is not carried out.
    pub async fn reconcile_once(&self, now: Millis) -> Result<Option<Advanced>, ApiError> {
        let Some(claimed) = self.claim(Mode::Shadow, now).await? else {
            return Ok(None);
        };
        let decision = step(&claimed.desired, &claimed.observed, now);
        self.release(claimed, decision, now).await
    }
    /// Gives the computer back, due when the decision says.
    async fn release(
        &self,
        claimed: Claimed,
        decision: Decision,
        now: Millis,
    ) -> Result<Option<Advanced>, ApiError> {
        // A decision that would change something is made again after a wait,
        // not in a loop: nobody carries it out here.
        let check_at = decision.check_at.max(now + deadlines::LOOK_EVERY);
        let saved = sqlx::query("UPDATE zuse_rust_computers SET due_at=CASE WHEN updated_at=$5 THEN $4 ELSE due_at END,lease_token=NULL,lease_expires_at=NULL WHERE workspace_id=$1 AND lease_token=$2 AND epoch=$3")
            .bind(&claimed.computer.0)
            .bind(&claimed.token)
            .bind(claimed.epoch)
            .bind(check_at)
            .bind(claimed.updated_at)
            .execute(&self.pool)
            .await?;
        if saved.rows_affected() == 0 {
            // Another worker has it now, with a later epoch.
            return Ok(None);
        }
        Ok(Some(Advanced {
            computer: claimed.computer,
            epoch: claimed.epoch,
            decision,
        }))
    }
    async fn claim(&self, mode: Mode, now: Millis) -> Result<Option<Claimed>, ApiError> {
        let token = uuid::Uuid::new_v4().to_string();
        // A computer it runs is looked at as soon as its rows change.
        let changed = match mode {
            Mode::Controller => {
                " OR EXISTS(SELECT 1 FROM api_cloud_workspaces w WHERE w.workspace_id=zuse_rust_computers.workspace_id AND w.revision IS DISTINCT FROM zuse_rust_computers.source_revision)"
            }
            _ => "",
        };
        // Read with the claim, so a switch that was thrown counts at once.
        let allowed: &[&str] = match mode {
            Mode::Controller => &["on"],
            _ => &["on", "shadow"],
        };
        let row = sqlx::query(&format!("UPDATE zuse_rust_computers SET epoch=epoch+1,lease_token=$1,lease_expires_at=$2 WHERE workspace_id=(SELECT workspace_id FROM zuse_rust_computers WHERE mode=$4 AND EXISTS(SELECT 1 FROM zuse_rust_computer_switch s WHERE s.value=ANY($5)) AND (due_at<=$3{changed}) AND (lease_expires_at IS NULL OR lease_expires_at<=$3) ORDER BY due_at LIMIT 1 FOR UPDATE SKIP LOCKED) RETURNING workspace_id,epoch,updated_at,{COLUMNS}"))
            .bind(&token)
            .bind(now + deadlines::LEASE)
            .bind(now)
            .bind(mode.word())
            .bind(allowed)
            .fetch_optional(&self.pool)
            .await?;
        let Some(row) = row else { return Ok(None) };
        let ComputerView {
            desired, observed, ..
        } = read(&row).inspect_err(|error| {
            let computer: String = row.try_get("workspace_id").unwrap_or_default();
            tracing::error!(computer, code = error.code, "Computer record not read");
        })?;
        Ok(Some(Claimed {
            computer: ComputerId(row.try_get("workspace_id")?),
            epoch: row.try_get("epoch")?,
            token,
            desired,
            observed,
            updated_at: row.try_get("updated_at")?,
        }))
    }
}
struct Claimed {
    computer: ComputerId,
    epoch: i64,
    token: String,
    desired: Desired,
    observed: Observed,
    /// Tells whether an intent or a fact arrived since the claim: then the
    /// computer stays due.
    updated_at: i64,
}
