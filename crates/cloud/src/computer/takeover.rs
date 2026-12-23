//! Running a computer: from a decision to what has to happen to the older
//! code's operation, which does the work.
//!
//! ```text
//! claim (lease + epoch) ─▶ read rows ─▶ step() ─▶ plan() ─▶ Hand
//!                                                            │ runtime/controller.rs
//!                                  finish: record, next due ◀┘
//! ```
//! The older code's operations and jobs are the hands: they hold the provider
//! receipts and the guest's directives. In `controller` mode only this module
//! starts one, continues one or replaces one ([`MARKER`] keeps the older
//! workers away), so a computer goes back to them by its mode alone.
use super::{
    legacy::{Doing, Reading, meaning},
    record::Effect,
    *,
};
use zuse_protocol::computer_control::Cause;

/// `request_config` field the older deciders and workers look at. A server
/// that does not know it simply runs the computer again.
pub const MARKER: &str = "rustComputerController";
/// Whether the controller runs this computer, from its workspace row.
pub fn controlled(row: &serde_json::Value) -> bool {
    !row["request_config"][MARKER].is_null()
}

/// What to do with the older code's operation on this computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Hand {
    /// Nothing until the decision's next check.
    Rest,
    /// Take the operation in progress one step further.
    Continue,
    /// Put it to sleep, replacing whatever is in progress. With a cause: it
    /// is given up on, and the computer shows why.
    Sleep(Option<Cause>),
    Wake,
    /// The provider call of the operation in progress is lost: look at the
    /// machine again and repeat it if needed.
    Again,
    Repair,
    Capture,
}

/// What came of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Something changed: decide again at once.
    Moved,
    /// Nothing to do before this time.
    Idle(Millis),
    /// The supervisor started the runtime three times in ten minutes, and each
    /// time it was killed for lack of memory: the rule of [`policy`] is met.
    OutOfMemory,
    /// It failed with this code of the older code.
    Failed(String),
    /// The computer changed before anything was done: this decision is void.
    Void,
}

/// One computer, held by this worker until [`Controller::finish`].
pub(crate) struct Turn {
    claimed: Claimed,
    record: Record,
    pub hand: Hand,
    pub decision: Decision,
    pub doing: Doing,
    /// The workspace revision that was decided on.
    pub revision: i64,
    /// The older code is kept away. Without this the controller stays away
    /// itself, until the rollout has put the marker and the mode in line.
    pub marked: bool,
}
impl Turn {
    pub fn computer(&self) -> &str {
        &self.claimed.computer.0
    }
    pub fn epoch(&self) -> i64 {
        self.claimed.epoch
    }
    pub fn token(&self) -> &str {
        &self.claimed.token
    }
}

/// Decides from what was read, and starts the step in the record. Failures
/// of an overdue step are recorded here, so a decision always comes out.
pub(super) fn decide(reading: &mut Reading, epoch: i64, now: Millis) -> (Decision, Hand) {
    let record = &mut reading.record;
    let mut decision = step(&record.desired, &record.observed, now);
    // Each round ends a step or decides; a failure cannot end twice.
    for _ in 0..4 {
        let Because::StepOver(cause) = decision.because else {
            break;
        };
        record.failed(cause, now);
        record.settle(now);
        decision = step(&record.desired, &record.observed, now);
    }
    let hand = plan(reading, &decision);
    if matches!(hand, Hand::Sleep(_))
        && !wanted_awake(reading, now)
        && reading.record.desired.presence == Presence::Awake
    {
        reading.record.observed.answered = reading.asked_at;
    }
    if let Some(step) = &decision.step {
        // A step that nobody can start is not in progress.
        if hand != Hand::Rest || matches!(step, Step::GiveUp { .. }) {
            let wanted = reading.record.desired.presence;
            reading.record.begin(format!("{epoch}"), step, now);
            // What is wanted stands in the rows, also after giving up:
            // reading it there again must not look like a new wish.
            reading.record.desired.presence = wanted;
        }
    }
    (decision, hand)
}

fn wanted_awake(reading: &Reading, now: Millis) -> bool {
    let record = &reading.record;
    record.observed.wanted_awake(&record.desired, now)
}
fn plan(reading: &Reading, decision: &Decision) -> Hand {
    let would = meaning(decision);
    let failed = match decision.because {
        Because::Failed(cause) => Some(cause),
        _ => None,
    };
    // Waiting before the next try: the wait is the decision.
    let holding_off = decision.step.is_none() && failed.is_some();
    if reading.held {
        return Hand::Rest;
    }
    match reading.doing {
        Doing::Nothing => match would {
            Doing::Sleeping => Hand::Sleep(failed),
            Doing::Waking => Hand::Wake,
            // Nobody else starts the runtime of a computer that is up.
            Doing::Repairing => Hand::Repair,
            Doing::Starting if matches!(decision.step, Some(Step::Start { .. })) => Hand::Repair,
            Doing::Archiving => Hand::Capture,
            // Its last operation is done and only has to say so.
            _ if reading.jobs_waiting && !holding_off => Hand::Continue,
            _ => Hand::Rest,
        },
        // These own the computer's identity for a while and end by themselves,
        // in success or in a state that waits for a person.
        Doing::Rebuilding
        | Doing::Repairing
        | Doing::Archiving
        | Doing::Removing
        | Doing::Creating => Hand::Continue,
        Doing::Updating => match would {
            Doing::Sleeping => Hand::Sleep(failed),
            _ => Hand::Rest,
        },
        // Its operation is unfinished and nothing is left that would finish
        // it. Whatever is wanted next starts from a sleeping machine.
        Doing::Waking | Doing::Starting | Doing::Sleeping
            if !reading.jobs_waiting && !holding_off && !reading.first_start =>
        {
            Hand::Sleep(None)
        }
        Doing::Waking | Doing::Starting if reading.first_start && reading.jobs_waiting => {
            Hand::Continue
        }
        Doing::Waking | Doing::Starting => match (&decision.step, would) {
            (Some(Step::GiveUp { cause }), _) => Hand::Sleep(Some(*cause)),
            (_, Doing::Sleeping) => Hand::Sleep(failed),
            // At rest with a wake that nobody finishes: the computer is
            // paused, and the wake would block it for good.
            (None, Doing::Nothing) if reading.record.desired.presence != Presence::Awake => {
                Hand::Sleep(None)
            }
            _ if holding_off => Hand::Rest,
            (Some(Step::Wake), _) if reading.effect_lost && failure_seen(reading) => Hand::Again,
            _ => Hand::Continue,
        },
        Doing::Sleeping => match &decision.step {
            // How often a wake failed before it does not delay the sleep.
            _ if holding_off && reading.operation_failed => Hand::Rest,
            Some(Step::Sleep { .. }) if reading.effect_lost && failure_seen(reading) => Hand::Again,
            // A message during the sleep waits for its end.
            _ => Hand::Continue,
        },
        Doing::Waiting | Doing::GivingUp => Hand::Rest,
    }
}
fn failure_seen(reading: &Reading) -> bool {
    reading.record.observed.failure.is_some()
}

/// Joins what the rows say now with what this module remembers.
pub(super) fn remembered(reading: &mut Reading, wanted: Presence, before: &Observed, now: Millis) {
    let asked_at = reading.asked_at;
    let presence = reading.record.desired.presence;
    // The first look after a takeover: whom the older code slept it on is not
    // asking any more.
    let answered = match before.machine {
        None => reading.slept_after,
        Some(_) => before.answered,
    };
    reading.without_answered(answered);
    let o = &mut reading.record.observed;
    o.answered = answered;
    o.silent_since = match o.runtime.as_ref().map(|seen| &seen.value) {
        Some(Runtime::Unreachable) => before.silent_since.or(Some(now)),
        _ => None,
    };
    if o.silent_since
        .is_some_and(|since| now - since >= deadlines::RUNTIME_LOST)
    {
        o.runtime = Some(Seen {
            value: Runtime::NotStarted,
            at: now,
        });
    }
    o.unmet_since = before.unmet_since;
    // The first look after a takeover: what the older code gave up on stays
    // given up, with a reason that is still in the rows.
    let first = before.machine.is_none();
    let given_up = o.failure.filter(|f| first && f.given_up);
    o.failure = before.failure.or(given_up);
    o.in_progress = before.in_progress.clone();
    if o.failure
        .is_some_and(|f| f.given_up && asked_at.is_some_and(|at| at > f.at))
    {
        // Somebody asked again after we stopped trying.
        o.failure = None;
        o.unmet_since = None;
    }
    if presence != wanted {
        o.asked_for(presence);
    }
    if let Some(step) = &mut o.in_progress
        && reading.effect_accepted
    {
        step.effect = Effect::Accepted;
    }
    reading.record.settle(now);
}

impl Controller {
    /// Claims one computer in `controller` mode that is due, or whose rows
    /// changed since it was decided on.
    pub(crate) async fn take(&self, now: Millis) -> Result<Option<Turn>, ApiError> {
        let Some(claimed) = self.claim(Mode::Controller, now).await? else {
            return Ok(None);
        };
        let rows = self.rows(&claimed.computer, now).await.inspect_err(|error| {
            tracing::error!(computer = %claimed.computer.0, code = error.code, "Computer not read; trying again");
        })?;
        let Some((rows, revision)) = rows else {
            self.forget(&claimed.computer.0).await?;
            return Ok(None);
        };
        Ok(Some(self.turn(claimed, &rows, revision, now)))
    }
    fn turn(&self, claimed: Claimed, rows: &legacy::Rows, revision: i64, now: Millis) -> Turn {
        let mut reading = rows.read(self.idle_ms, now);
        remembered(
            &mut reading,
            claimed.desired.presence,
            &claimed.observed,
            now,
        );
        let (decision, hand) = decide(&mut reading, claimed.epoch, now);
        Turn {
            claimed,
            hand,
            decision,
            doing: reading.doing,
            record: reading.record,
            revision,
            marked: controlled(&rows.workspace),
        }
    }
    /// Whether the lease is still held and the decision still stands, under
    /// the caller's lock on the workspace. Until the caller commits, nobody
    /// else can decide for this computer.
    pub(crate) async fn confirm(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        turn: &Turn,
        now: Millis,
    ) -> Result<bool, ApiError> {
        let held: Option<i64> = sqlx::query_scalar("SELECT epoch FROM zuse_rust_computers WHERE workspace_id=$1 AND mode='controller' AND lease_token=$2 AND epoch=$3 FOR UPDATE")
            .bind(turn.computer()).bind(turn.token()).bind(turn.epoch())
            .fetch_optional(&mut **tx).await?;
        if held.is_none() {
            return Ok(false);
        }
        let Some((rows, _)) = Self::rows_on(&mut **tx, &turn.claimed.computer, now).await? else {
            return Ok(false);
        };
        let marked = controlled(&rows.workspace);
        let mut reading = rows.read(self.idle_ms, now);
        remembered(
            &mut reading,
            turn.claimed.desired.presence,
            &turn.claimed.observed,
            now,
        );
        let (_, hand) = decide(&mut reading, turn.claimed.epoch, now);
        Ok(marked && hand == turn.hand)
    }
    /// Keeps the lease while a provider or guest call runs.
    pub(crate) async fn renew(&self, turn: &Turn, now: Millis) -> Result<bool, ApiError> {
        Ok(sqlx::query("UPDATE zuse_rust_computers SET lease_expires_at=$4,updated_at=GREATEST(updated_at+1,$5) WHERE workspace_id=$1 AND lease_token=$2 AND epoch=$3")
            .bind(turn.computer()).bind(turn.token()).bind(turn.epoch()).bind(now + deadlines::LEASE).bind(now)
            .execute(&self.pool).await?.rows_affected() == 1)
    }
    /// Stores what came of the turn and gives the computer back. `false`:
    /// another worker has it by now and this result is dropped.
    pub(crate) async fn finish(
        &self,
        mut turn: Turn,
        outcome: Outcome,
        now: Millis,
    ) -> Result<bool, ApiError> {
        let due = match outcome {
            Outcome::Void => {
                // The rest of the lease is the wait: a computer whose rows
                // changed is claimed before it is due. It stays due since
                // now, so one that never gets a decision is `overdue`.
                return Ok(sqlx::query("UPDATE zuse_rust_computers SET due_at=LEAST(due_at,$4),lease_expires_at=$5 WHERE workspace_id=$1 AND lease_token=$2 AND epoch=$3")
                    .bind(turn.computer()).bind(turn.token()).bind(turn.epoch()).bind(now)
                    // Losing a race is over in a moment; a missing marker
                    // waits for the rollout.
                    .bind(now + if turn.marked { 250 } else { 1_000 })
                    .execute(&self.pool).await?.rows_affected() == 1);
            }
            Outcome::Moved => now,
            Outcome::Idle(at) => at.min(turn.decision.check_at),
            Outcome::OutOfMemory => {
                for _ in 0..3 {
                    turn.record.failed(Cause::OutOfMemory, now);
                }
                turn.record.settle(now);
                now
            }
            Outcome::Failed(code) => {
                let cause = cause::of_legacy(&code);
                turn.record.failed(cause, now);
                let count = turn.record.observed.failure.map_or(1, |f| f.count);
                tracing::info!(
                    computer = turn.computer(),
                    epoch = turn.epoch(),
                    code,
                    ?cause,
                    count,
                    "A computer step failed"
                );
                now + deadlines::backoff(count)
            }
        };
        let record = &turn.record;
        let json = |value: Result<serde_json::Value, _>| value.map_err(unreadable());
        let observed = &record.observed;
        let saved = sqlx::query("UPDATE zuse_rust_computers SET generation=$4,desired_presence=$5,desired_reason='rows',desired_base=$6,awake_until=$7,observed=$8,step=$9,failure=$10,source_revision=$11,due_at=$12,updated_at=GREATEST(updated_at+1,$13),lease_token=NULL,lease_expires_at=NULL WHERE workspace_id=$1 AND lease_token=$2 AND epoch=$3")
            .bind(turn.computer()).bind(turn.token()).bind(turn.epoch())
            .bind(record.generation)
            .bind(word(&record.desired.presence)?)
            .bind(&record.desired.base)
            .bind(record.desired.awake_until)
            .bind(json(serde_json::to_value(observed))?)
            .bind(observed.in_progress.as_ref().map(serde_json::to_value).map(json).transpose()?)
            .bind(observed.failure.as_ref().map(serde_json::to_value).map(json).transpose()?)
            .bind(turn.revision)
            .bind(due.max(now))
            .bind(now)
            .execute(&self.pool).await?.rows_affected() == 1;
        Ok(saved)
    }
    /// Computers whose machine runs an hour after it should have slept: held
    /// for a person, or a sleep that does not happen. The controller's own
    /// computers are not in the older code's warning.
    pub async fn left_running(&self, now: Millis) -> Result<Vec<String>, ApiError> {
        Ok(sqlx::query_scalar("SELECT workspace_id FROM zuse_rust_computers WHERE mode='controller' AND machine_state IN ('starting','running','standby') AND awake_until<$1 ORDER BY workspace_id LIMIT 100")
            .bind(now - deadlines::LEFT_RUNNING).fetch_all(&self.pool).await?)
    }
    /// Computers in `controller` mode that nobody decided on for `late`: the
    /// older code's safety nets do not see them, so this has to be loud. A
    /// lease says nothing here: whoever claims a computer and fails renews it.
    /// Only a decision and a call that is still running move `updated_at`.
    pub async fn overdue(&self, late: Millis, now: Millis) -> Result<i64, ApiError> {
        Ok(sqlx::query_scalar("SELECT count(*) FROM zuse_rust_computers WHERE mode='controller' AND due_at<$1 AND updated_at<$1")
            .bind(now - late).fetch_one(&self.pool).await?)
    }
}
