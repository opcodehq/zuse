//! From what someone reported to a [`Cause`]. The only place that reads an
//! exit code, a refusal code or a provider error.
use super::record::StepKind;
use crate::providers::ProviderError;
use zuse_protocol::{
    cloud_computers::REPOSITORY_NETWORK_UNAVAILABLE,
    computer_control::{Cause, Exit, Facts, Reply, ReplyStatus, RuntimeState},
};

/// Rust's exit code for a panic.
const PANIC: i32 = 101;

/// The status a computer shows that was stopped for lack of memory.
pub(crate) const OUT_OF_MEMORY: &str = "cloud_computer_out_of_memory";

/// A signal a process raises by its own fault: SIGILL, SIGTRAP, SIGABRT,
/// SIGBUS, SIGFPE, SIGSEGV, SIGSYS. Any other came from outside.
fn own_fault(signal: i32) -> bool {
    matches!(signal, 4 | 5 | 6 | 7 | 8 | 11 | 31)
}

/// Why a runtime process ended, or `None` when it was asked to.
/// `proven`: this version already showed that it runs on this computer.
pub(super) fn of_exit(exit: &Exit, proven: bool, starts: u32) -> Option<Cause> {
    if let Some(code) = exit.refusal.as_deref() {
        return Some(of_code(code));
    }
    if exit.out_of_memory == Some(true) {
        return Some(Cause::OutOfMemory);
    }
    let crashed = match (exit.signal, exit.code) {
        (Some(signal), _) if !own_fault(signal) => return Some(Cause::Killed),
        (Some(_), _) => true,
        (None, Some(0)) => return None,
        (None, Some(126 | 127)) => return Some(Cause::BinaryCannotStart),
        (None, code) => code == Some(PANIC),
    };
    Some(match (proven, crashed) {
        // One exit can be bad luck; two starts that never got as far as the
        // proof are the binary.
        (false, _) if starts >= 2 => Cause::HealthProofFailed,
        (true, true) => Cause::Killed,
        _ => Cause::Unrecognized,
    })
}

/// A launcher, supervisor or runtime refusal code. An unknown one is
/// [`Cause::Unrecognized`], so a code this server never heard of can only
/// repeat a step.
pub(super) fn of_code(code: &str) -> Cause {
    match code {
        OUT_OF_MEMORY => Cause::OutOfMemory,
        "launcher_harness_release_refused" | "launcher_exit_126" | "launcher_exit_127" => {
            Cause::BinaryCannotStart
        }
        "runtime_supervisor_resume_unconfirmed" => Cause::ResumeUnconfirmed,
        "runtime_supervisor_repair_in_progress"
        | "runtime_supervisor_recovery_busy"
        | "runtime_supervisor_update_rollback_in_progress"
        | "runtime_supervisor_runtime_busy"
        | "runtime_supervisor_runtime_not_quiesced"
        | "runtime_repair_in_progress"
        | "runtime_repair_recovery_busy"
        | "runtime_repair_shutdown_pending" => Cause::GuestBusy,
        "runtime_supervisor_fenced"
        | "runtime_supervisor_recovery_fenced"
        | "runtime_repair_identity_fenced" => Cause::GuestFenced,
        REPOSITORY_NETWORK_UNAVAILABLE => Cause::NetworkNotReady,
        _ => Cause::Unrecognized,
    }
}

/// Why the runtime is not running, in the supervisor's words.
pub(crate) fn of_facts(facts: &Facts) -> Option<Cause> {
    let runtime = &facts.runtime;
    if runtime.state != RuntimeState::Exited {
        return None;
    }
    let exit = runtime.exit.clone().unwrap_or_default();
    of_exit(
        &exit,
        runtime.local_proof_at.is_some(),
        runtime.starts_this_boot,
    )
}

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the guest adapters that call it arrive in phases 3 and 4"
    )
)]
pub(super) fn of_reply(reply: &Reply) -> Option<Cause> {
    (reply.status == ReplyStatus::Refused).then(|| of_code(reply.code.as_deref().unwrap_or("")))
}

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the driver that calls providers arrives in phase 3"
    )
)]
pub(super) fn of_provider(error: &ProviderError) -> Cause {
    match error {
        ProviderError::NotFound => Cause::MachineMissing,
        ProviderError::Rejected => Cause::ProviderRejected,
        ProviderError::RateLimited | ProviderError::Unavailable | ProviderError::Conflict => {
            Cause::ProviderUnavailable
        }
        ProviderError::OutcomeUnknown | ProviderError::InvalidResponse => {
            Cause::ProviderOutcomeUnknown
        }
    }
}

/// An error code the older code stored with a job. It has one code for most
/// provider and guest errors, so most of them say little.
pub(super) fn of_legacy(code: &str) -> Cause {
    match code {
        "cloud_retained_machine_missing" | "cloud_provider_machine_missing" => {
            Cause::MachineMissing
        }
        "cloud_provider_rejected" => Cause::ProviderRejected,
        "cloud_provider_outcome_unknown" | "cloud_provider_invalid_response" => {
            Cause::ProviderOutcomeUnknown
        }
        "cloud_retained_provider_failed"
        | "cloud_provider_unavailable"
        | "cloud_provider_rate_limited"
        | "cloud_provider_conflict" => Cause::ProviderUnavailable,
        code => of_code(code),
    }
}

/// A step that reached its deadline without its result. Time alone is never
/// evidence about a binary.
pub(super) fn of_timeout(kind: StepKind) -> Cause {
    match kind {
        StepKind::Create | StepKind::Wake | StepKind::Sleep | StepKind::Remove => {
            Cause::ProviderOutcomeUnknown
        }
        StepKind::Quiesce => Cause::QuiesceUnanswered,
        StepKind::Start => Cause::ResumeUnconfirmed,
        StepKind::PrepareLauncher => Cause::LauncherUnproven,
        _ => Cause::Unrecognized,
    }
}
