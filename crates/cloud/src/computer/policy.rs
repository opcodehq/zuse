//! One row per cause: what to do about it, how often, and what then.
use super::{deadlines::AWAKE_WITHIN, record::Millis};
use zuse_protocol::computer_control::Cause;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    /// Choose the same step again after a growing wait.
    Retry,
    /// The same, after a fresh look at the guest.
    LookThenRetry,
    /// Start again with a new boot credential.
    NewGrant,
    /// Bring the previous version back.
    Restore,
    Repair,
    /// Leave it alone. The overall limit still applies.
    Wait,
    GiveUp,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Limit {
    /// This many failures in a row are handled with the action.
    Times(u32),
    /// Since the first failure.
    For(Millis),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Policy {
    pub action: Action,
    pub limit: Limit,
    pub then: Action,
}

pub(super) fn policy(cause: Cause) -> Policy {
    use Action::*;
    let row = |action, limit, then| Policy {
        action,
        limit,
        then,
    };
    match cause {
        Cause::BinaryCannotStart | Cause::HealthProofFailed => {
            row(Restore, Limit::Times(1), GiveUp)
        }
        Cause::ResumeUnconfirmed => row(LookThenRetry, Limit::For(AWAKE_WITHIN), GiveUp),
        Cause::GuestBusy => row(LookThenRetry, Limit::For(AWAKE_WITHIN), GiveUp),
        Cause::GuestFenced => row(Repair, Limit::Times(1), GiveUp),
        // The third time within `MEMORY_WINDOW` is the last.
        Cause::OutOfMemory => row(Retry, Limit::Times(2), GiveUp),
        Cause::Killed => row(Retry, Limit::Times(3), Repair),
        Cause::ProviderUnavailable | Cause::ProviderOutcomeUnknown => {
            row(Retry, Limit::For(AWAKE_WITHIN), GiveUp)
        }
        Cause::ProviderRejected => row(GiveUp, Limit::Times(0), GiveUp),
        // The next look finds no machine, and the step function decides
        // whether an archive can replace it.
        Cause::MachineMissing => row(Retry, Limit::Times(3), GiveUp),
        Cause::NetworkNotReady => row(Retry, Limit::For(AWAKE_WITHIN), GiveUp),
        Cause::ServerUnreachable => row(Wait, Limit::Times(u32::MAX), GiveUp),
        Cause::CredentialExpired => row(NewGrant, Limit::Times(1), GiveUp),
        Cause::StorageNotAttached => row(LookThenRetry, Limit::Times(3), GiveUp),
        // Only holds updates back; the computer itself works.
        Cause::LauncherUnproven => row(Retry, Limit::Times(5), Wait),
        // Matters only before a capture, which needs the runtime's word
        // that everything is saved. A plain sleep goes ahead without it.
        Cause::QuiesceUnanswered => row(Retry, Limit::Times(3), GiveUp),
        Cause::Unrecognized => row(Retry, Limit::For(AWAKE_WITHIN), GiveUp),
    }
}
