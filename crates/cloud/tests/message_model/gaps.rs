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
}

/// Empty when the server branch implements the plan.
pub(super) const OPEN: &[Gap] = &[
    Gap::RetryRule,
    Gap::WakeRule,
    Gap::CancelReceipt,
    Gap::IdOnlyDedupe,
    Gap::RecordsRead,
    Gap::ActsRepeatable,
    Gap::FileExpiry,
    Gap::RetryKeepsPlace,
];

/// Named cases that fail today because of an open gap: the case, the finding
/// reported to the server stream, and words its failure must contain. A
/// listed case is still run. While it fails that way the test passes and
/// prints why; once it passes the test fails until its line is removed
/// here, so a gap that closes is seen. A listed case that fails any other way
/// fails the test.
pub(super) const PENDING: &[(&str, &str, &str)] = &[
    (
        "flow_18_runtime_killed_mid_turn",
        "finding 1 (a turn that acted runs again by itself)",
        "not run again: its turn had acted",
    ),
    (
        "waiting_input_turn_on_a_replaced_computer_ends_and_blocks_nothing",
        "finding 1 (a turn that acted runs again by itself)",
        "not to run again by itself",
    ),
    (
        "gap_turn_lost_before_it_ran_runs_again_on_an_old_runtime",
        "finding 2 (a turn lost before it ran is not run again on an old runtime)",
        "M1 to run again by itself",
    ),
    (
        "gap_cancelled_id_never_runs_again",
        "finding 3 (a cancelled id is accepted again)",
        "late copy of a cancelled id",
    ),
    (
        "gap_cancel_of_an_unknown_id_leaves_a_tombstone",
        "finding 4 (a cancel is refused, not answered)",
        "never saw to be answered cancelled",
    ),
    (
        "gap_cancel_of_a_started_message_answers_its_receipt",
        "finding 4 (a cancel is refused, not answered)",
        "cancel of a started message",
    ),
    (
        "gap_wake_is_tried_three_times_then_asks_for_attention",
        "finding 5 (one wake per message, no wake rule)",
        "wake 2 for M1",
    ),
    (
        "bug_new_intern_left_asleep",
        "finding 5 (one wake per message, no wake rule)",
        "start the sleeping computer for the first message",
    ),
    (
        "gap_same_id_with_other_bytes_answers_the_stored_receipt",
        "finding 6 (a repeat with other bytes is refused)",
        "other bytes to be answered with the stored receipt",
    ),
    (
        "history_of_200_entries_is_readable",
        "finding 7 (records past the newest 64 finished are unreachable)",
        "through the read",
    ),
    (
        "gap_an_act_that_no_longer_applies_answers_the_current_receipt",
        "finding 8 (an act that no longer applies is refused)",
        "of a finished message to be answered with its receipt",
    ),
    (
        "file_is_kept_while_its_message_shows_retry",
        "finding 9 (a file is deleted after seven days while its message shows Retry)",
        "to be kept past seven days",
    ),
    (
        "gap_message_that_runs_again_keeps_its_place_after_an_edit",
        "finding 10 (after an edit or a move, a message that runs again by itself is passed)",
        "the message that runs again to be sent first",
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
