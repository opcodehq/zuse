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
    /// Contract: every act is repeatable (one that already applied or no
    /// longer applies answers the current receipt); `message-changed` only
    /// for edit/move on a stale revision and non-cancel acts on an unknown
    /// id. Today's requests refuse by their own codes.
    ActsRepeatable,
    /// I7: a file is kept while a message that names it is not terminal.
    /// Today a file is deleted seven days after upload whoever waits for it.
    FileExpiry,
    /// Flow 18b: a message that runs again by itself goes ahead of those
    /// behind it. Today an edit or a move of any waiting message renumbers
    /// the line, and the one that runs again loses its place.
    RetryKeepsPlace,
    /// I5: records start in accept order. Two messages lost one after the
    /// other and run again by themselves come back in reverse: each goes to
    /// the head of the line, so the later one is ahead of the earlier.
    RetryOrder,
    /// Plan 3 "Wake rule": a message that was sealed while its computer was
    /// starting is looked at again when its next wake is due. Today nothing
    /// looks at a sealed message on a timer: when that start fails it stays
    /// sealed on a sleeping computer after one wake.
    SealedWake,
    /// I4: an attempt that acted never runs again by itself. The retry rule
    /// reads the last report the server took; a turn that acted and whose
    /// computer was lost before that report arrived would run again. Closed
    /// by the runtime saying that it acts before it does (the model's
    /// computer does); a runtime from before `acted` keeps the plan's rule.
    ActedUnreported,
    /// Liveness: the computer's lease is answered. Today, when a computer
    /// that started again reports a command it kept before the server handed
    /// it out again, every later lease is refused
    /// (`cloud_task_dispatch_execution_fenced`): no message and no answer
    /// reaches the computer any more.
    LeaseWedge,
    /// Flow 18: a turn whose computer is gone does not leave the chat busy.
    /// Today a turn the computer had taken or was running still reads so
    /// after the server forced that computer to sleep while the account had
    /// no plan: nothing ends it until a message wakes the computer.
    BusyAsleep,
}

/// Empty when the server branch implements the plan.
pub(super) const OPEN: &[Gap] = &[
    Gap::FileExpiry,
    Gap::RetryOrder,
    Gap::SealedWake,
    Gap::LeaseWedge,
    Gap::BusyAsleep,
];

/// Named cases that fail today because of an open gap: the case, the finding
/// reported to the server stream, and words its failure must contain. A
/// listed case is still run. While it fails that way the test passes and
/// prints why; once it passes the test fails until its line is removed
/// here, so a gap that closes is seen. A listed case that fails any other way
/// fails the test.
pub(super) const PENDING: &[(&str, &str, &str)] = &[
    (
        "steer_with_other_settings_joins_the_running_turn",
        "ZUSE-316 (a steer with other settings joins the running turn; contract-3)",
        "to join the running turn",
    ),
    (
        "command_reported_before_it_is_handed_out_again_does_not_stop_the_lease",
        "finding 14 (every lease is refused after a restarted computer reports a kept command first)",
        "the lease to be answered",
    ),
    (
        "gap_wake_is_tried_three_times_then_asks_for_attention",
        "finding 12 (a sealed message is not woken again after its computer's start failed)",
        "wake 2 for M1",
    ),
    (
        "file_is_kept_while_its_message_shows_retry",
        "finding 9 (a file is deleted after seven days while its message shows Retry)",
        "to be kept past seven days",
    ),
    (
        "file_is_kept_while_its_message_waits",
        "finding 9 (a file is deleted after seven days while its message shows Retry)",
        "to be kept past seven days",
    ),
];

pub(super) fn pending(case: &str) -> Option<(&'static str, &'static str)> {
    PENDING
        .iter()
        .find(|(name, ..)| *name == case)
        .map(|(_, finding, words)| (*finding, *words))
}

pub(super) fn open(gap: Gap) -> bool {
    OPEN.contains(&gap)
}
