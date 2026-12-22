//! Retained launch that recovers from an in-place runtime update the
//! computer's image can no longer launch.
//!
//! ```text
//! launch ── exit 0 ─────────────────────────────────────────────▶ launched
//!   └─ fails ─▶ classify the launcher's output (launch_report::classify)
//!       ├─ anything but an incompatibility code ─▶ provider failure (retried;
//!       │    the binary is never touched)
//!       └─ incompatibility code ─▶ repair (root, infra/cloud/runtime-update-launch-repair.py)
//!                ├─ not-applicable ─▶ provider failure (retried as before)
//!                ├─ failed ─────────▶ cloud_runtime_launch_incompatible
//!                └─ rolled-back ──▶ record it (taken by the lifecycle worker)
//!                                   and launch once more
//!                                     ├─ exit 0 ─▶ launched
//!                                     └─ fails ──▶ cloud_runtime_launch_incompatible
//! ```
//!
//! The image's harness gate refuses a runtime whose `--version` differs from
//! the version its harness release was built for. An in-place swap re-execs
//! without that gate, so such a computer works until its first cold launch,
//! which then fails on every retry (2026-11-24). The repair puts back the
//! binary the update replaced through the root helper's standard rollback.
//!
//! Only a failure that shows the installed binary itself cannot start on
//! this image may roll it back ([`rollback_eligible`]). A supervisor refusal
//! (`runtime_supervisor_resume_unconfirmed`, fenced, busy, a repair or
//! recovery in progress) comes from a runtime that is running: rolling back
//! under it silently moved two production computers from 0.29.1 to 0.28.6
//! (2026-12-22, ZUSE-302).
use crate::providers::{ExecResult, ProviderError};
use async_trait::async_trait;
use serde::Deserialize;
use std::sync::Mutex;
use std::time::Duration;

use super::machine_layout::Layout;

/// The runtime could not be launched even after its incompatible in-place
/// update was rolled back, or the rollback itself failed.
pub const LAUNCH_INCOMPATIBLE: &str = "cloud_runtime_launch_incompatible";

const REPAIR: &str = include_str!("../../../../infra/cloud/runtime-update-launch-repair.py");
/// Most launcher output kept for diagnosis (the tail, after scrubbing).
const TAIL_BYTES: usize = 1024;
/// Inside the lifecycle job's 120 s lease, with both launches.
const REPAIR_TIMEOUT: Duration = Duration::from_secs(60);

/// Launcher codes ([`super::launch_report::classify`]) that prove the
/// installed runtime cannot start on this image: the harness gate refused
/// its version, or the binary could not be executed at all (126: not
/// executable or wrong format, 127: missing). Everything else, every
/// supervisor refusal included, is a lifecycle or provider failure that a
/// retry resolves and that a rollback could only make worse.
const INCOMPATIBLE_CODES: [&str; 3] = [
    "launcher_harness_release_refused",
    "launcher_exit_126",
    "launcher_exit_127",
];

/// Whether a failed launch with this classified code may roll back an
/// in-place update.
pub(crate) fn rollback_eligible(code: &str) -> bool {
    INCOMPATIBLE_CODES.contains(&code)
}

/// A rollback this server performed, kept until the lifecycle worker records
/// it ([`take_rollback`]): the computer's pinned runtime follows it back and
/// the update offer starts a fresh attempt at the computer's next check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Rollback {
    pub from_sha256: String,
    pub to_sha256: String,
    pub from_version: Option<String>,
    pub to_version: Option<String>,
}

/// Rollbacks performed and not yet recorded, keyed by workspace. Bounded:
/// an entry is only useful to the attempt that produced it.
static ROLLBACKS: Mutex<Vec<(String, Rollback)>> = Mutex::new(Vec::new());
const KEPT_ROLLBACKS: usize = 64;

fn remember(workspace: &str, rollback: Rollback) {
    let mut kept = ROLLBACKS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    kept.retain(|(id, _)| id != workspace);
    kept.push((workspace.to_owned(), rollback));
    let excess = kept.len().saturating_sub(KEPT_ROLLBACKS);
    kept.drain(..excess);
}

/// The rollback performed for `workspace`'s last launch, if not yet taken.
pub(crate) fn take_rollback(workspace: &str) -> Option<Rollback> {
    let mut kept = ROLLBACKS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let index = kept.iter().position(|(id, _)| id == workspace)?;
    Some(kept.remove(index).1)
}

/// Put back a rollback whose record failed, so the next attempt retries it.
pub(crate) fn keep_rollback(workspace: &str, rollback: Rollback) {
    remember(workspace, rollback);
}

/// Runs one shell command on a computer.
#[async_trait]
pub(crate) trait Exec: Send + Sync {
    async fn exec(&self, machine: &str, command: &str) -> Result<ExecResult, ProviderError>;
}

/// Why a retained launch failed, for the lifecycle's error code.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum LaunchFailure {
    Provider(ProviderError),
    Incompatible,
}

#[derive(Deserialize)]
struct RepairResult {
    outcome: String,
    #[serde(default)]
    code: Option<String>,
    #[serde(default, rename = "fromVersion")]
    from_version: Option<String>,
    #[serde(default, rename = "toVersion")]
    to_version: Option<String>,
    #[serde(default, rename = "fromSha256")]
    from_sha256: Option<String>,
    #[serde(default, rename = "toSha256")]
    to_sha256: Option<String>,
}

/// The repair command: the helper runs as root from stdin-free `-c`.
pub(crate) fn repair_command() -> String {
    format!(
        "sudo -n /usr/bin/python3 -I -B -c '{}'",
        REPAIR.replace('\'', "'\\''")
    )
}

/// Launch the retained runtime with `launch`; on a failure that shows the
/// installed runtime cannot start, roll back its in-place update once and
/// launch again.
pub(crate) async fn launch(
    exec: &dyn Exec,
    machine: &str,
    workspace: &str,
    layout: Layout,
    launch: &str,
) -> Result<(), LaunchFailure> {
    let first = exec
        .exec(machine, launch)
        .await
        .map_err(LaunchFailure::Provider)?;
    super::launch_report::record(machine, &first);
    if first.exit_code == 0 {
        return Ok(());
    }
    tracing::warn!(
        workspace,
        exit_code = first.exit_code,
        output = %tail(&first),
        "Retained runtime launch failed"
    );
    let code = super::launch_report::classify(first.exit_code, &tail(&first));
    if !rollback_eligible(&code) {
        // The runtime may well be running (a resume it did not confirm in
        // time, a fence, a repair in progress): the lifecycle retries the
        // same runtime. Never touch the binary on this evidence.
        tracing::info!(
            workspace,
            code = %code,
            "Retained runtime launch failed for a reason a rollback cannot fix; retrying"
        );
        return Err(LaunchFailure::Provider(ProviderError::Unavailable));
    }
    // Only root bases keep the root helper's journal and `previous` binary.
    if layout != Layout::Root {
        return Err(LaunchFailure::Provider(ProviderError::Unavailable));
    }
    let repaired =
        match tokio::time::timeout(REPAIR_TIMEOUT, exec.exec(machine, &repair_command())).await {
            Ok(Ok(result)) if result.exit_code == 0 => parse(&result.stdout),
            _ => None,
        };
    let Some(repaired) = repaired else {
        tracing::warn!(workspace, "Runtime launch repair gave no result");
        return Err(LaunchFailure::Provider(ProviderError::Unavailable));
    };
    match repaired.outcome.as_str() {
        "rolled-back" => {}
        "failed" => {
            tracing::warn!(
                workspace,
                code = repaired.code.as_deref().map(scrub_code),
                "Runtime launch repair failed"
            );
            return Err(LaunchFailure::Incompatible);
        }
        _ => {
            tracing::info!(
                workspace,
                code = repaired.code.as_deref().map(scrub_code),
                "Runtime launch repair not applicable"
            );
            return Err(LaunchFailure::Provider(ProviderError::Unavailable));
        }
    }
    tracing::warn!(
        workspace,
        from = repaired.from_version.as_deref().map(scrub_code),
        to = repaired.to_version.as_deref().map(scrub_code),
        "Rolled back an in-place runtime update the image could not launch"
    );
    let valid_sha = |value: &Option<String>| {
        value
            .as_deref()
            .filter(|v| v.len() == 64 && v.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
            .map(str::to_owned)
    };
    if let (Some(from_sha256), Some(to_sha256)) = (
        valid_sha(&repaired.from_sha256),
        valid_sha(&repaired.to_sha256),
    ) {
        remember(
            workspace,
            Rollback {
                from_sha256,
                to_sha256,
                from_version: repaired
                    .from_version
                    .as_deref()
                    .map(scrub_code)
                    .map(str::to_owned),
                to_version: repaired
                    .to_version
                    .as_deref()
                    .map(scrub_code)
                    .map(str::to_owned),
            },
        );
    }
    let second = exec
        .exec(machine, launch)
        .await
        .map_err(LaunchFailure::Provider)?;
    super::launch_report::record(machine, &second);
    if second.exit_code == 0 {
        return Ok(());
    }
    tracing::warn!(
        workspace,
        exit_code = second.exit_code,
        output = %tail(&second),
        "Retained runtime launch failed after the rollback"
    );
    Err(LaunchFailure::Incompatible)
}

fn parse(stdout: &[u8]) -> Option<RepairResult> {
    if stdout.len() > 4096 {
        return None;
    }
    let line = std::str::from_utf8(stdout)
        .ok()?
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())?;
    serde_json::from_str(line).ok()
}

/// A short machine-readable value from the guest, never free text.
fn scrub_code(value: &str) -> &str {
    if !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+:-".contains(&b))
    {
        value
    } else {
        "invalid"
    }
}

/// The last [`TAIL_BYTES`] of stderr (else stdout), printable ASCII only,
/// with anything that looks like a credential replaced.
pub(crate) fn tail(result: &ExecResult) -> String {
    let source = if result.stderr.is_empty() {
        &result.stdout
    } else {
        &result.stderr
    };
    let start = source.len().saturating_sub(TAIL_BYTES * 4);
    let text: String = String::from_utf8_lossy(&source[start..])
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() || c == ' ' {
                c
            } else {
                ' '
            }
        })
        .collect();
    let words: Vec<&str> = text.split(' ').filter(|w| !w.is_empty()).collect();
    // `password: value`, `token "value"`, `Authorization Bearer x`: the word
    // after a credential label is a value, whatever its shape.
    // A quoted value runs until its closing quote, across spaces.
    let mut quote: Option<char> = None;
    let scrubbed = words
        .iter()
        .enumerate()
        .map(|(index, word)| {
            if let Some(open) = quote {
                if word.ends_with(open) {
                    quote = None;
                }
                return "[redacted]".to_owned();
            }
            let value = if index > 0 && labels_secret(words[index - 1]) {
                Some(*word)
            } else {
                // `"password":"value…` keeps its value after the separator.
                word.split_once(['=', ':'])
                    .filter(|(name, value)| !value.is_empty() && secret_name(name))
                    .map(|(_, value)| value)
            };
            if let Some(value) = value {
                if let Some(open) = value.chars().next().filter(|c| matches!(c, '"' | '\''))
                    && (value.len() == 1 || !value[1..].ends_with(open))
                {
                    quote = Some(open);
                }
                if index > 0 && labels_secret(words[index - 1]) {
                    return "[redacted]".to_owned();
                }
            }
            scrub_word(word)
        })
        .collect::<Vec<_>>()
        .join(" ");
    let cut = scrubbed.len().saturating_sub(TAIL_BYTES);
    scrubbed[cut..].to_owned()
}

const SECRET_KEYS: [&str; 7] = [
    "token",
    "secret",
    "key",
    "password",
    "passwd",
    "credential",
    "authorization",
];
fn secret_name(name: &str) -> bool {
    let lower = name
        .trim_matches(|c: char| "\"'{},[]".contains(c))
        .to_ascii_lowercase();
    !lower.is_empty() && SECRET_KEYS.iter().any(|k| lower.contains(k))
}
/// A bare credential label whose value is the next word: `password:`,
/// `"token":`, `secret`, `Authorization`.
fn labels_secret(word: &str) -> bool {
    let name = word.strip_suffix(':').unwrap_or(word);
    word.eq_ignore_ascii_case("bearer")
        || ((word.ends_with(':') || !word.contains(['=', ':'])) && secret_name(name))
}
fn scrub_word(word: &str) -> String {
    // `name=value`, `name:value`, `"name":"value"`.
    for separator in ['=', ':'] {
        if let Some((name, value)) = word.split_once(separator) {
            if !value.is_empty() && secret_name(name) {
                return format!("{name}{separator}[redacted]");
            }
        }
    }
    // Long opaque runs (JWTs, API keys, signatures) are never kept.
    let opaque = word
        .split(|c: char| !(c.is_ascii_alphanumeric() || "-_+/.".contains(c)))
        .any(|run| {
            run.len() >= 32
                && run.chars().any(|c| c.is_ascii_digit())
                && run.chars().any(|c| c.is_ascii_alphabetic())
        });
    if opaque || word.to_ascii_lowercase().starts_with("bearer") {
        "[redacted]".to_owned()
    } else {
        word.to_owned()
    }
}

#[cfg(test)]
mod scrub_tests {
    use super::*;
    fn scrubbed(stderr: &str) -> String {
        tail(&ExecResult {
            stdout: Vec::new(),
            stderr: stderr.as_bytes().to_vec(),
            exit_code: 1,
        })
    }
    #[test]
    fn credential_values_are_redacted_in_every_field_shape() {
        for line in [
            "password: correct-horse-battery-staple",
            "token correct-horse-battery-staple",
            "\"password\":\"correct-horse-battery-staple\"",
            "secret=correct-horse-battery-staple",
            "Authorization: Bearer correct-horse-battery-staple",
            "password: \"correct horse battery staple\" then",
            "\"password\":\"correct horse battery staple\",\"user\":\"x\"",
            "token 'correct horse battery staple'",
        ] {
            let out = scrubbed(line);
            assert!(
                !out.contains("correct") && !out.contains("horse") && !out.contains("staple"),
                "{line} -> {out}"
            );
        }
        // Ordinary failure text stays readable.
        assert_eq!(
            scrubbed("harness release failed: ValueError"),
            "harness release failed: ValueError"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct Script {
        answers: Mutex<Vec<Result<ExecResult, ProviderError>>>,
        commands: Mutex<Vec<String>>,
    }
    impl Script {
        fn new(answers: Vec<Result<ExecResult, ProviderError>>) -> Self {
            Self {
                answers: Mutex::new(answers.into_iter().rev().collect()),
                commands: Mutex::new(vec![]),
            }
        }
        fn commands(&self) -> Vec<String> {
            self.commands.lock().unwrap().clone()
        }
    }
    #[async_trait]
    impl Exec for Script {
        async fn exec(&self, _: &str, command: &str) -> Result<ExecResult, ProviderError> {
            self.commands.lock().unwrap().push(command.to_owned());
            self.answers.lock().unwrap().pop().expect("unexpected exec")
        }
    }
    fn exit(code: i32, stdout: &str, stderr: &str) -> Result<ExecResult, ProviderError> {
        Ok(ExecResult {
            stdout: stdout.as_bytes().to_vec(),
            stderr: stderr.as_bytes().to_vec(),
            exit_code: code,
        })
    }
    const LAUNCH: &str = "launch-rust-runtime";
    const ROLLED_BACK: &str = r#"{"fromSha256":"cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc","fromVersion":"0.26.1","outcome":"rolled-back","toSha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","toVersion":"0.26.0","updateId":"u"}"#;

    /// REGRESSION GUARD (2026-11-24): a computer updated in place to a version
    /// its image's harness gate refuses failed every resume until the deadline.
    #[tokio::test]
    async fn an_incompatible_update_is_rolled_back_and_launched_once_more() {
        let exec = Script::new(vec![
            exit(1, "", "harness release failed: ValueError"),
            exit(0, ROLLED_BACK, ""),
            exit(0, "", ""),
        ]);
        assert_eq!(launch(&exec, "m", "w", Layout::Root, LAUNCH).await, Ok(()));
        let commands = exec.commands();
        assert_eq!(commands.len(), 3);
        assert!(commands[1].starts_with("sudo -n /usr/bin/python3 -I -B -c '"));
        assert!(commands[1].contains("runtime_launch_repair_rollback_failed"));
        assert_eq!(commands[2], LAUNCH);
        let rollback = take_rollback("w").expect("the rollback is kept for the worker");
        assert_eq!(
            (rollback.from_sha256.len(), rollback.to_sha256.len()),
            (64, 64)
        );
        assert_eq!(rollback.to_version.as_deref(), Some("0.26.0"));
        assert_eq!(take_rollback("w"), None);
    }

    /// Which classified launcher codes may roll an in-place update back.
    #[test]
    fn only_codes_that_prove_the_binary_cannot_start_roll_back() {
        for (code, eligible) in [
            // The image cannot run the installed runtime.
            ("launcher_harness_release_refused", true),
            ("launcher_exit_126", true),
            ("launcher_exit_127", true),
            // A running runtime, or the lifecycle itself: never.
            ("runtime_supervisor_resume_unconfirmed", false),
            ("runtime_supervisor_fenced", false),
            ("runtime_supervisor_recovery_fenced", false),
            ("runtime_supervisor_runtime_busy", false),
            ("runtime_supervisor_repair_in_progress", false),
            ("runtime_supervisor_recovery_busy", false),
            ("runtime_supervisor_update_rollback_in_progress", false),
            ("runtime_supervisor_operation_conflict", false),
            ("runtime_supervisor_cold_recovery_unavailable", false),
            ("runtime_supervisor_handoff_failed", false),
            ("runtime_supervisor_client_failed", false),
            ("runtime_supervisor_not_accepted", false),
            ("runtime_supervisor_missing", false),
            ("launcher_runtime_hash_mismatch", false),
            ("launcher_exit_1", false),
            ("launcher_exit_255", false),
        ] {
            assert_eq!(rollback_eligible(code), eligible, "{code}");
        }
    }

    /// REGRESSION GUARD (2026-12-22, ZUSE-302): a memory resume the live core
    /// did not confirm in time rolled two prod computers back from 0.29.1 to
    /// 0.28.6. It must be retried with the same binary: no repair command,
    /// nothing rolled back, a retryable provider failure.
    #[tokio::test]
    async fn an_unconfirmed_resume_is_retried_without_touching_the_binary() {
        for refusal in [
            "runtime_supervisor_resume_unconfirmed",
            "runtime_supervisor_fenced",
            "runtime_supervisor_repair_in_progress",
            "runtime_supervisor_recovery_busy",
            "runtime_supervisor_update_rollback_in_progress",
            "runtime_supervisor_handoff_failed",
        ] {
            let workspace = format!("w-{refusal}");
            let exec = Script::new(vec![exit(1, "", refusal)]);
            assert_eq!(
                launch(&exec, "m", &workspace, Layout::Root, LAUNCH).await,
                Err(LaunchFailure::Provider(ProviderError::Unavailable)),
                "{refusal}"
            );
            assert_eq!(exec.commands(), vec![LAUNCH.to_owned()], "{refusal}");
            assert_eq!(take_rollback(&workspace), None, "{refusal}");
        }
        // The retry: the same runtime launches, still nothing repaired.
        let exec = Script::new(vec![exit(0, "", "")]);
        assert_eq!(
            launch(&exec, "m", "w-retry", Layout::Root, LAUNCH).await,
            Ok(())
        );
        assert_eq!(exec.commands(), vec![LAUNCH.to_owned()]);
    }

    /// A binary the launcher cannot execute is an incompatibility too.
    #[tokio::test]
    async fn a_runtime_that_cannot_be_executed_is_rolled_back() {
        let exec = Script::new(vec![
            exit(126, "", "cannot execute binary file: Exec format error"),
            exit(0, ROLLED_BACK, ""),
            exit(0, "", ""),
        ]);
        assert_eq!(
            launch(&exec, "m", "w-exec", Layout::Root, LAUNCH).await,
            Ok(())
        );
        assert_eq!(exec.commands().len(), 3);
        assert!(take_rollback("w-exec").is_some());
    }
}
