//! Where the code under test is known to differ from SIMPLE-PLAN.md.
//!
//! The model follows the plan. Each entry here names one plan rule the server
//! branch has not built yet and switches the matching assertion to what the
//! code does today, so the seeds keep exploring everything else. The list
//! must be empty before the model signs off: `no_plan_gap_remains` fails
//! while it is not, and each named case that depends on a gap fails with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Gap {
    /// Plan 2 "Automatic retry": only a turn that provably did nothing runs
    /// again by itself. Today every lost turn does, up to three times.
    RetryRule,
    /// Plan 3 "Wake rule": `wake.rs`, three wakes per message, then
    /// `computer-needs-attention`. Today: one wake per message.
    WakeRule,
    /// Plan 2 "Cancel is always answered with a receipt": tombstone for an
    /// unknown id, a receipt for a started message, a cancelled id never runs.
    CancelReceipt,
    /// Plan 2 "Dedupe is the id alone": a repeat with other bytes answers the
    /// stored receipt. Today it is refused.
    IdOnlyDedupe,
    /// Plan 2 records read with `since` and `ids`: every record reachable at
    /// any history length. Today: the newest 64 finished.
    RecordsRead,
}

/// Empty when the server branch implements the plan.
pub(super) const OPEN: &[Gap] = &[
    Gap::RetryRule,
    Gap::WakeRule,
    Gap::CancelReceipt,
    Gap::IdOnlyDedupe,
    Gap::RecordsRead,
];

pub(super) fn open(gap: Gap) -> bool {
    OPEN.contains(&gap)
}
