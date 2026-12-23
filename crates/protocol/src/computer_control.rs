//! What the server and a cloud computer's supervisor say to each other: the
//! server sends one command at a time, the supervisor carries it out and
//! reports facts. The supervisor never decides what a failure means.
//!
//! Design: `internal-docs/foundation/one-computer-controller.md`.
//!
//! This file is the only definition. The supervisor is Python and lives in
//! the base image, so both sides read the same examples in
//! `crates/protocol/fixtures/computer-control/v1/`: this module's tests and
//! `infra/cloud/tests/computer-control.py`. Never edit a fixture that has
//! shipped; add one.
//!
//! ```text
//! server ── CommandFrame { generation, epoch, stepId, command } ─▶ supervisor
//!        ◀─ Reply { stepId, status, code }
//!        ◀─ Facts { runtime, swap, launcher }
//! ```
//! Commands are strict: a field or action the supervisor does not know is
//! refused, so the server sends a new one only where [`SUPERVISOR_VERSION`]
//! or [`CAPABILITY`] says it may. Facts and replies are tolerant: a newer
//! supervisor may add fields and values.
use serde::{Deserialize, Serialize};

/// The runtime reports its local health proof before it contacts the server
/// and hands a swap to its supervisor.
pub const CAPABILITY: &str = "rust-computer-controller-v1";
/// `controllerVersion` in the supervisor's `ping` answer.
pub const SUPERVISOR_VERSION: u32 = 1;
/// The frame version both sides write.
pub const VERSION: u32 = 1;

/// Why a frame was refused. The same codes come from the Python parser.
pub const FRAME_INVALID: &str = "computer_control_frame_invalid";
pub const VERSION_UNSUPPORTED: &str = "computer_control_version_unsupported";
pub const FENCE_INVALID: &str = "computer_control_fence_invalid";
pub const STEP_ID_INVALID: &str = "computer_control_step_id_invalid";
pub const COMMAND_INVALID: &str = "computer_control_command_invalid";
pub const ORDER_INVALID: &str = "computer_control_order_invalid";

/// Longest a standing order may let a new runtime go without its proof.
pub const MAX_PROOF_WITHIN_MS: u32 = 10 * 60 * 1000;
/// Most starts a standing order may allow before it counts exits as failure,
/// and most restarts a killed runtime may get.
pub const MAX_ATTEMPTS: u32 = 10;

/// Ids the server issues for steps and updates.
pub fn step_id_valid(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}
/// A runtime release: lowercase hex SHA-256 of its binary.
pub fn sha256_valid(sha: &str) -> bool {
    sha.len() == 64
        && sha
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// One command. `generation` names the computer's life, `epoch` the lease
/// that sent it: a supervisor refuses an epoch lower than the highest it has
/// seen. Repeating a `stepId` returns the recorded answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommandFrame {
    pub version: u32,
    pub generation: u64,
    pub epoch: u64,
    pub step_id: String,
    pub command: Command,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "action",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Command {
    /// Start this version, or resume it when its process is parked.
    Start {
        sha256: String,
        restart_if_killed: RestartOrder,
    },
    /// Ask the runtime to stop. `full` ends the process; otherwise it may
    /// park with its memory kept.
    Stop { full: bool },
    /// End on a version that runs, and report which.
    Swap { to: String, order: StandingOrder },
    /// Put this earlier version back.
    Restore { to: String },
}

/// Start the same version again when something killed it. It names no other
/// version, so it can never change what the computer runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RestartOrder {
    pub times: u32,
    pub within_ms: u32,
}

/// The server's decision, made before the swap, about when the previous
/// version comes back. The supervisor applies it at most once.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StandingOrder {
    pub previous: String,
    pub proof_within_ms: u32,
    /// How many exits before the proof [`RestoreTrigger::ExitedBeforeProof`]
    /// takes.
    pub exits_before_proof: u32,
    pub restore_on: Vec<RestoreTrigger>,
}

/// Closed on purpose: there is no "anything else", and a kill or an
/// out-of-memory stop is not in the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RestoreTrigger {
    CannotExec,
    LauncherRefused,
    ExitedBeforeProof,
    NoProofInTime,
}

/// Reads and checks a command frame. The code says what was wrong with it.
pub fn parse_command(value: &serde_json::Value) -> Result<CommandFrame, &'static str> {
    let object = value.as_object().ok_or(FRAME_INVALID)?;
    let version = object.get("version").and_then(|v| v.as_u64());
    if version.ok_or(FRAME_INVALID)? != u64::from(VERSION) {
        return Err(VERSION_UNSUPPORTED);
    }
    const FIELDS: [&str; 5] = ["version", "generation", "epoch", "stepId", "command"];
    if object.len() != FIELDS.len() || !FIELDS.iter().all(|field| object.contains_key(*field)) {
        return Err(FRAME_INVALID);
    }
    // Integers past 2^53 are not the same number in every JSON reader.
    let fence = |field: &str| {
        object[field]
            .as_u64()
            .is_some_and(|n| (1..=(1 << 53)).contains(&n))
    };
    if !fence("generation") || !fence("epoch") {
        return Err(FENCE_INVALID);
    }
    if !object["stepId"].as_str().is_some_and(step_id_valid) {
        return Err(STEP_ID_INVALID);
    }
    let frame = serde_json::from_value::<CommandFrame>(value.clone()).map_err(|_| {
        if object["command"]["action"] == "swap" && object["command"]["order"].is_object() {
            ORDER_INVALID
        } else {
            COMMAND_INVALID
        }
    })?;
    match &frame.command {
        Command::Start {
            sha256,
            restart_if_killed,
        } => {
            if !sha256_valid(sha256)
                || restart_if_killed.times > MAX_ATTEMPTS
                || restart_if_killed.within_ms == 0
            {
                return Err(COMMAND_INVALID);
            }
        }
        Command::Stop { .. } => {}
        Command::Restore { to } => {
            if !sha256_valid(to) {
                return Err(COMMAND_INVALID);
            }
        }
        Command::Swap { to, order } => {
            if !sha256_valid(to) {
                return Err(COMMAND_INVALID);
            }
            if !sha256_valid(&order.previous)
                || order.previous == *to
                || !(1..=MAX_PROOF_WITHIN_MS).contains(&order.proof_within_ms)
                || !(1..=MAX_ATTEMPTS).contains(&order.exits_before_proof)
                || order.restore_on.is_empty()
            {
                return Err(ORDER_INVALID);
            }
        }
    }
    Ok(frame)
}

/// The supervisor's answer to a command. A refusal's code is here, never
/// only on stderr.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reply {
    pub version: u32,
    pub step_id: String,
    pub status: ReplyStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReplyStatus {
    /// Started; watch the facts for the result.
    Accepted,
    /// This step id already ran to its end.
    Done,
    Refused,
    /// A status a newer supervisor added.
    #[serde(other)]
    Unknown,
}

/// What the supervisor sees now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Facts {
    pub version: u32,
    pub boot_nonce: String,
    pub generation: u64,
    /// Highest epoch a command carried; 0 before the first.
    pub epoch: u64,
    pub runtime: RuntimeFacts,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swap: Option<SwapFacts>,
    /// The launcher's runtime compatibility the base states. Absent: a base
    /// whose launcher runs only its own version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launcher_compatibility: Option<u32>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeFacts {
    pub state: RuntimeState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
    /// How the last process ended, when none runs now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<Exit>,
    /// Starts of this version since the machine booted.
    #[serde(default)]
    pub starts_this_boot: u32,
    /// When this version proved it runs here: it opened its storage and its
    /// local socket. Needs no network.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_proof_at: Option<i64>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RuntimeState {
    NotStarted,
    Starting,
    Running,
    /// Asleep with its memory kept.
    Parked,
    Exited,
    #[serde(other)]
    Unknown,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Exit {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signal: Option<i32>,
    /// The service's cgroup counted an out-of-memory kill. Absent: the
    /// supervisor cannot tell, which is not "no".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub out_of_memory: Option<bool>,
    /// The launcher's or runtime's own refusal code, when it gave one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwapFacts {
    pub step_id: String,
    pub to: String,
    pub previous: String,
    pub outcome: SwapOutcome,
    /// The trigger that brought the previous version back.
    #[serde(
        default,
        deserialize_with = "crate::skew::known_or_none",
        skip_serializing_if = "Option::is_none"
    )]
    pub restored_because: Option<RestoreTrigger>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SwapOutcome {
    InProgress,
    /// The new version gave its local proof.
    Proven,
    Restored,
    /// Nothing was swapped.
    Failed,
    #[serde(other)]
    Unknown,
}

/// Why a computer is not doing what we want. One cause has one action
/// (`crates/cloud/src/computer/policy.rs`). Stored with the computer, so a
/// value a newer server wrote reads as [`Cause::Unrecognized`], which only
/// ever repeats the same step.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Cause {
    /// The binary cannot run on this machine at all.
    BinaryCannotStart,
    /// It ran, and ended or went silent before its local proof.
    HealthProofFailed,
    /// The runtime did not answer a resume in time. It may well be running.
    ResumeUnconfirmed,
    /// The supervisor is in the middle of something else.
    GuestBusy,
    /// The computer holds another identity or generation.
    GuestFenced,
    OutOfMemory,
    Killed,
    ProviderUnavailable,
    /// The provider may have accepted the call.
    ProviderOutcomeUnknown,
    ProviderRejected,
    MachineMissing,
    NetworkNotReady,
    /// The runtime runs and cannot reach us. Says nothing about the binary.
    ServerUnreachable,
    CredentialExpired,
    StorageNotAttached,
    /// An old base whose launcher has not been shown to run newer versions.
    LauncherUnproven,
    QuiesceUnanswered,
    /// Anything else, and any cause this build does not know.
    #[serde(other)]
    Unrecognized,
}
impl Cause {
    pub const ALL: [Self; 18] = [
        Self::BinaryCannotStart,
        Self::HealthProofFailed,
        Self::ResumeUnconfirmed,
        Self::GuestBusy,
        Self::GuestFenced,
        Self::OutOfMemory,
        Self::Killed,
        Self::ProviderUnavailable,
        Self::ProviderOutcomeUnknown,
        Self::ProviderRejected,
        Self::MachineMissing,
        Self::NetworkNotReady,
        Self::ServerUnreachable,
        Self::CredentialExpired,
        Self::StorageNotAttached,
        Self::LauncherUnproven,
        Self::QuiesceUnanswered,
        Self::Unrecognized,
    ];
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn fixtures() -> Vec<(String, Value)> {
        let directory = concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/computer-control/v1");
        let mut found: Vec<_> = std::fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|e| e == "json"))
            .map(|path| {
                let name = path.file_stem().unwrap().to_str().unwrap().to_owned();
                let body = std::fs::read_to_string(&path).unwrap();
                (name, serde_json::from_str(&body).unwrap())
            })
            .collect();
        found.sort_by(|a, b| a.0.cmp(&b.0));
        assert!(found.len() >= 20, "only {} fixtures", found.len());
        found
    }

    #[test]
    fn every_shared_example_reads_the_same_here_as_in_the_supervisor() {
        for (name, fixture) in fixtures() {
            let frame = &fixture["frame"];
            match fixture["kind"].as_str().unwrap() {
                "command" => match (fixture["refusal"].as_str(), parse_command(frame)) {
                    (None, Ok(read)) => {
                        assert_eq!(&serde_json::to_value(&read).unwrap(), frame, "{name}")
                    }
                    (Some(code), Err(got)) => assert_eq!(got, code, "{name}"),
                    (expected, got) => panic!("{name}: expected {expected:?}, read {got:?}"),
                },
                "facts" => {
                    let read: Facts = serde_json::from_value(frame.clone()).expect(&name);
                    // What this build writes is a fixed point: nothing is
                    // lost on a second pass.
                    let written = serde_json::to_value(&read).unwrap();
                    assert_eq!(
                        serde_json::from_value::<Facts>(written.clone()).unwrap(),
                        read
                    );
                    if fixture["newerPeer"] != true {
                        assert_eq!(&written, frame, "{name}");
                    }
                }
                "reply" => {
                    let read: Reply = serde_json::from_value(frame.clone()).expect(&name);
                    if fixture["newerPeer"] != true {
                        assert_eq!(&serde_json::to_value(&read).unwrap(), frame, "{name}");
                    }
                }
                other => panic!("{name}: unknown kind {other}"),
            }
        }
    }

    #[test]
    fn a_cause_a_newer_server_wrote_reads_as_unrecognized() {
        let read: Cause = serde_json::from_value(json!("disk-on-fire")).unwrap();
        assert_eq!(read, Cause::Unrecognized);
        for cause in Cause::ALL {
            let written = serde_json::to_value(cause).unwrap();
            assert_eq!(serde_json::from_value::<Cause>(written).unwrap(), cause);
        }
    }

    #[test]
    fn a_standing_order_cannot_name_a_kill_or_an_unknown_reason() {
        for trigger in ["killed", "out-of-memory", "any", "server-unreachable"] {
            assert!(serde_json::from_value::<RestoreTrigger>(json!(trigger)).is_err());
        }
    }
}
