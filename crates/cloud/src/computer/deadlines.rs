//! Every wait in the controller, in one table. A step cannot be stored
//! without its deadline (migration 0115 checks it too).
use super::record::{Millis, StepKind};

const SECOND: Millis = 1_000;
const MINUTE: Millis = 60 * SECOND;
const HOUR: Millis = 60 * MINUTE;

/// How long a claim lasts. Longer than any one provider or guest call.
pub(super) const LEASE: Millis = 60 * SECOND;
/// Between two looks at something we are waiting for. The gap grows with the
/// age of what we know, so a provider outage is not a request storm.
pub(super) const LOOK_EVERY: Millis = 5 * SECOND;
pub(super) fn look_gap(age: Millis) -> Millis {
    (age / 4).clamp(LOOK_EVERY, BACKOFF_MAX)
}
/// A provider call whose outcome is unknown is judged only by a look taken
/// this long after it.
pub(super) const EFFECT_SETTLE: Millis = 90 * SECOND;
/// Older machine facts are not enough to change a machine on.
pub(super) const MACHINE_FRESH: Millis = MINUTE;
/// A serving runtime that said nothing for this long is looked at.
pub(super) const RUNTIME_SILENT: Millis = 3 * MINUTE;
/// A runtime whose credential ran out, and which still says nothing after we
/// have watched for this long, is not running any more. Counted from our own
/// first look, so that after an outage of ours every runtime has the time to
/// come back.
pub(super) const RUNTIME_LOST: Millis = 3 * MINUTE;
/// From wanting a computer awake to a runtime that serves, all steps and
/// retries included.
pub(super) const AWAKE_WITHIN: Millis = 10 * MINUTE;
/// The same, when it is rebuilt from an archive.
pub(super) const RESTORED_WITHIN: Millis = 30 * MINUTE;
/// The same, when the runtime runs but cannot reach us: our outage must not
/// put working computers to sleep after ten minutes.
pub(super) const UNREACHABLE_WITHIN: Millis = HOUR;
/// From wanting a new base to a runtime that serves on it: the capture, and
/// everything around it.
pub(super) const REBUILT_WITHIN: Millis = 4 * HOUR;
/// Retries wait at most this long.
pub(super) const BACKOFF_MAX: Millis = 5 * MINUTE;
/// The longest a healthy awake computer goes without a check.
pub(super) const AWAKE_RECHECK: Millis = 10 * MINUTE;
/// A computer at rest changes only by an intent. The provider
/// reconciliation pass audits its machine meanwhile.
pub(super) const REST_RECHECK: Millis = 24 * HOUR;
/// How long a new wish to be awake holds before activity facts take over.
pub(super) const AWAKE_GRACE: Millis = HOUR;
/// Kills for lack of memory count together when they are this close, also when
/// the runtime served in between.
pub(super) const MEMORY_WINDOW: Millis = 10 * MINUTE;
/// A machine that still runs this long after it should sleep is reported.
pub(super) const LEFT_RUNNING: Millis = HOUR;
/// Local health proof after a swap.
pub(super) const PROOF_WITHIN: Millis = MINUTE;

/// How long one step may take before it counts as failed.
pub(super) fn deadline(kind: StepKind) -> Millis {
    match kind {
        StepKind::Quiesce => 2 * MINUTE,
        StepKind::Create | StepKind::Wake | StepKind::Sleep | StepKind::Remove => 10 * MINUTE,
        StepKind::Start | StepKind::Repair => 3 * MINUTE,
        StepKind::Restore => 2 * MINUTE,
        // The proof, and the previous version's proof after a restore.
        StepKind::Swap => 2 * PROOF_WITHIN + MINUTE,
        StepKind::PrepareLauncher => MINUTE,
        StepKind::Capture => 3 * HOUR,
        // Neither is ever in progress.
        StepKind::Look | StepKind::GiveUp => 0,
    }
}

/// Wait after the `count`th failure in a row.
pub(super) fn backoff(count: u32) -> Millis {
    (SECOND << count.min(16)).min(BACKOFF_MAX)
}
