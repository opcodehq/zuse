//! Why a message waits, as data. A code that is not listed is never a reason
//! to wait at the moment of sending: the sender gets it as the answer.
//!
//! Codes are the stored and wire strings apps already read (`queueError`,
//! `waitingFor`); the reason is what a message record shows.
use zuse_protocol::{
    cloud_handoff, cloud_runtime_updates as updates,
    cloud_task_commands::{QUEUE_COMPUTER_ASLEEP, QUEUE_PAUSED},
    messages::held,
};

/// When a code holds a message.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum When {
    /// Also at the moment of sending: only the computer is in the way.
    Always,
    /// Only once it waits. The person sending is there to be answered, so at
    /// the moment of sending these refuse.
    Waiting,
}
use When::{Always, Waiting};

/// The computer's runtime needs someone to look at it.
pub(in crate::runtime) const RECOVERY_REQUIRED: &str = "cloud_task_queue_runtime_recovery_required";
pub(super) const NEEDS_ATTENTION: &str = held::COMPUTER_NEEDS_ATTENTION;
/// A message used its three wakes and its computer did not start. Stored as
/// the reason itself: no single code of the lifecycle says it.
pub(super) const WAKES_USED: &str = NEEDS_ATTENTION;
const PLAN: &str = held::PLAN_OR_CREDITS_NEEDED;
const ACCESS: &str = held::SENDER_ACCESS_CHANGED;
const MOVING: &str = held::MOVING;

/// A new Intern's computer has not registered its conversation yet. It takes a
/// message only with the start it gave the conversation itself.
pub(super) const OPENING: &str = "cloud_task_conversation_opening";

const HELD: &[(&str, &str, When)] = &[
    (QUEUE_COMPUTER_ASLEEP, held::COMPUTER_ASLEEP, Always),
    (updates::RUNTIME_UPDATING, held::COMPUTER_UPDATING, Always),
    (updates::RUNTIME_UPDATE_UNAVAILABLE, NEEDS_ATTENTION, Always),
    (updates::CODEX_UPDATING, held::AGENT_UPDATING, Always),
    (updates::CODEX_UPDATE_REQUIRED, NEEDS_ATTENTION, Waiting),
    (updates::RESTARTING, held::COMPUTER_RESTARTING, Always),
    (updates::RECREATING, held::COMPUTER_RECREATING, Always),
    (RECOVERY_REQUIRED, NEEDS_ATTENTION, Always),
    (WAKES_USED, NEEDS_ATTENTION, Always),
    // A wake that could not start.
    (
        "cloud_lifecycle_transition_unavailable",
        NEEDS_ATTENTION,
        Always,
    ),
    (
        "cloud_lifecycle_runtime_update_required",
        NEEDS_ATTENTION,
        Always,
    ),
    (
        "cloud_lifecycle_quiescence_required",
        NEEDS_ATTENTION,
        Always,
    ),
    (
        "cloud_lifecycle_generation_invalid",
        NEEDS_ATTENTION,
        Always,
    ),
    (
        "cloud_transcript_store_unavailable",
        NEEDS_ATTENTION,
        Always,
    ),
    (OPENING, held::COMPUTER_STARTING, Always),
    (QUEUE_PAUSED, held::PAUSED_BY_PERSON, Waiting),
    (cloud_handoff::IN_PROGRESS, MOVING, Waiting),
    (cloud_handoff::CHAT_MOVED, MOVING, Waiting),
    ("workspace_plan_required", PLAN, Waiting),
    ("cloud_entitlement_required", PLAN, Waiting),
    ("cloud_billing_hold", PLAN, Waiting),
    ("cloud_billing_period_missing", PLAN, Waiting),
    ("cloud_usage_hold", PLAN, Waiting),
    ("cloud_usage_plan_required", PLAN, Waiting),
    ("cloud_member_limit_reached", PLAN, Waiting),
    ("workspace_machine_limit_reached", PLAN, Waiting),
    ("workspace_agreement_expired", PLAN, Waiting),
    ("managed_inference_subscription_required", PLAN, Waiting),
    ("cloud_task_queue_author_changed", ACCESS, Waiting),
    ("workspace_sharing_changed", ACCESS, Waiting),
];

/// Whether a send that met `code` is accepted and waits.
pub(super) fn holds_a_new_message(code: &str) -> bool {
    HELD.iter()
        .any(|(listed, _, when)| *listed == code && *when == Always)
}

/// What a waiting message's record says for `code`. A code nobody listed is
/// no reason a person can do anything about, so none is shown: the server
/// tries again, logs each time, and gives up after a while
/// (`task_commands/drain.rs`).
pub(super) fn reason(code: &str) -> Option<&'static str> {
    HELD.iter()
        .find(|(listed, ..)| *listed == code)
        .map(|(_, reason, _)| *reason)
}

/// The code apps read for a hold (`queueError`, `waitingFor`). A wake that
/// could not start and a conversation still opening are new to released apps;
/// to them the computer is asleep, which they word.
pub(in crate::runtime) fn queue_error(code: &str) -> &str {
    if code == OPENING || wake_failed(code) {
        QUEUE_COMPUTER_ASLEEP
    } else {
        code
    }
}

/// Whether `code` says that a wake could not start.
pub(super) fn wake_failed(code: &str) -> bool {
    code == WAKES_USED
        || code == "cloud_transcript_store_unavailable"
        || code.starts_with("cloud_lifecycle_")
}

/// Whether `code` says that the plan, credits or the sender's access are
/// missing: only a person ends that.
pub(super) fn needs_a_person(code: &str) -> bool {
    HELD.iter()
        .any(|(listed, reason, _)| *listed == code && [PLAN, ACCESS].contains(reason))
}

/// Whether anything here explains `code`, now or while a message waits.
pub(in crate::runtime) fn listed(code: &str) -> bool {
    HELD.iter().any(|(listed, ..)| *listed == code)
}

/// What keeps this computer from taking any message now, whatever it is.
/// Asleep is not one: a message wakes it.
pub(super) fn computer(row: &serde_json::Value) -> Option<&'static str> {
    use super::super::{lifecycle, recreation, repair};
    if recreation::leases_blocked(row) {
        // Brings the computer back up by itself.
        Some(updates::RECREATING)
    } else if lifecycle::valid_memory_recovery(row) {
        Some(RECOVERY_REQUIRED)
    } else if repair::restarting(row) {
        Some(updates::RESTARTING)
    } else if repair::leases_blocked(row) {
        Some(RECOVERY_REQUIRED)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_reason_to_wait_is_listed_once() {
        let mut codes: Vec<_> = HELD.iter().map(|(code, ..)| code).collect();
        codes.sort();
        codes.dedup();
        assert_eq!(codes.len(), HELD.len());
    }

    #[test]
    fn a_send_is_held_for_the_computer_and_refused_for_the_sender() {
        for code in [
            QUEUE_COMPUTER_ASLEEP,
            updates::RUNTIME_UPDATING,
            updates::CODEX_UPDATING,
            updates::RESTARTING,
            updates::RECREATING,
            "cloud_lifecycle_quiescence_required",
        ] {
            assert!(holds_a_new_message(code), "{code}");
        }
        for code in [
            "workspace_plan_required",
            "cloud_entitlement_required",
            "cloud_billing_hold",
            "cloud_task_model_not_installed",
            "cloud_task_command_idempotency_conflict",
            "cloud_workspace_unavailable",
            "agent_connection_required",
            cloud_handoff::CHAT_MOVED,
            "never seen before",
        ] {
            assert!(!holds_a_new_message(code), "{code}");
        }
        assert_eq!(reason("cloud_entitlement_required"), Some(PLAN));
        assert_eq!(reason("never seen before"), None);
    }
}
