//! Swap boundaries. Root bases hand the rename to the root helper through
//! `request.json`; an owned binary (Prized) is swapped here with a journal and
//! a kept `previous`, and rolls back if the new runtime never reaches health.
use super::{
    ARTIFACT_INVALID, Config, Layout, PROBE_FAILED, RESULT_MISMATCH, ROLLED_BACK, SWAP_FAILED,
    SWAP_UNCONFIRMED, State, read_json, stage, verify, write_json,
};
use anyhow::{Result, anyhow, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs::{File, OpenOptions},
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use zuse_protocol::cloud_runtime_updates::Outcome;

/// A root helper that acknowledged nothing for this long did not swap.
pub const UNCONFIRMED_AFTER_MS: i64 = 10 * 60 * 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Phase {
    /// Renamed into place; the new runtime has not started yet.
    Swapped,
    /// The new runtime started once and has not passed its startup checks.
    Probation,
    Committed,
    RolledBack,
    /// Nothing was swapped.
    Failed,
}
/// `<binary>/../../runtime-update/journal.json` (owned layout only).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Journal {
    pub version: u8,
    pub phase: Phase,
    pub update_id: String,
    pub sha256: String,
    pub previous_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    pub updated_at: i64,
}
pub fn read_journal(journal: &Path) -> Option<Journal> {
    read_json::<Journal>(&journal.join("journal.json")).filter(|j| j.version == 1)
}
fn write_journal(journal: &Path, value: &mut Journal) -> Result<()> {
    value.updated_at = crate::now_ms();
    write_json(&journal.join("journal.json"), value)
}

/// `/var/lib/zuse/runtime-update/result.json`, written by the root helper.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RootResult {
    pub update_id: String,
    pub outcome: Outcome,
    pub sha256: String,
    #[serde(default)]
    pub previous_sha256: Option<String>,
    #[serde(default)]
    pub error_code: Option<String>,
}
pub fn root_result(path: &Path, update_id: &str) -> Option<RootResult> {
    // Newer helpers keep each update's own outcome next to the shared slot,
    // so a later attempt cannot hide one this runtime still has to attest.
    let own = super::valid_update_id(update_id)
        .then(|| path.parent())
        .flatten()
        .map(|dir| dir.join("results").join(format!("{update_id}.json")))
        .and_then(|own| read_json::<RootResult>(&own));
    own.or_else(|| read_json::<RootResult>(path))
        .filter(|r| r.update_id == update_id)
}

/// SHA-256 of the image this process is running, even after a rename.
pub fn running_sha() -> Result<String> {
    #[cfg(target_os = "linux")]
    let path = PathBuf::from("/proc/self/exe");
    #[cfg(not(target_os = "linux"))]
    let path = std::env::current_exe()?;
    super::sha256_file(&path)
}

/// `<binary> runtime-capabilities` exits 0 within 5 s and reports a valid
/// receipt for exactly `sha256`.
pub fn probe(binary: &Path, sha256: &str) -> bool {
    let mut attempts = 0;
    let mut child = loop {
        match Command::new(binary)
            .arg("runtime-capabilities")
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => break child,
            // A just-written file can be briefly busy if another thread forked.
            Err(error) if error.raw_os_error() == Some(libc::ETXTBSY) && attempts < 20 => {
                attempts += 1;
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => return false,
        }
    };
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < Duration::from_secs(5) => {
                std::thread::sleep(Duration::from_millis(10))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
        }
    };
    let mut bytes = Vec::new();
    if !status.success()
        || child
            .stdout
            .take()
            .is_none_or(|out| out.take(8193).read_to_end(&mut bytes).is_err())
        || bytes.len() > 8192
    {
        return false;
    }
    serde_json::from_slice::<crate::capabilities::CommandAdmissionReceipt>(&bytes)
        .is_ok_and(|receipt| receipt.valid() && receipt.runtime_sha256.eq_ignore_ascii_case(sha256))
}

fn copy_executable(source: &Path, target: &Path) -> Result<()> {
    let _ = std::fs::remove_file(target);
    let mut input = File::open(source)?;
    let mut output = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(target)?;
    std::io::copy(&mut input, &mut output)?;
    output.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    output.sync_all()?;
    Ok(())
}
fn sync_parent(path: &Path) -> Result<()> {
    File::open(
        path.parent()
            .ok_or_else(|| anyhow!("runtime_update_path_invalid"))?,
    )?
    .sync_all()?;
    Ok(())
}
fn next_path(binary: &Path) -> Result<PathBuf> {
    Ok(binary
        .parent()
        .ok_or_else(|| anyhow!("runtime_update_path_invalid"))?
        .join(".zuse-cloud-runtime.next"))
}

/// Owned layout: copy → verify the copy → probe → keep `previous` → journal
/// `swapped` → rename. `Ok(Err(code))` means nothing was swapped; the journal
/// records it as `failed` for attestation.
pub fn owned_swap(
    config: &Config,
    journal: &Path,
    staged: &stage::Staged,
    previous_sha256: &str,
) -> Result<std::result::Result<(), &'static str>> {
    let release = &staged.file.release;
    stage::write_pending(
        config,
        &stage::Pending {
            update_id: staged.file.update_id.clone(),
            sha256: release.sha256.clone(),
            version: release.version.clone(),
            previous_sha256: previous_sha256.into(),
            requested_at: crate::now_ms(),
        },
    )?;
    let mut entry = Journal {
        version: 1,
        phase: Phase::Failed,
        update_id: staged.file.update_id.clone(),
        sha256: release.sha256.clone(),
        previous_sha256: previous_sha256.into(),
        error_code: None,
        updated_at: 0,
    };
    let next = next_path(&config.binary)?;
    copy_executable(&staged.binary, &next)?;
    let refused = if verify::binary(&next, release).is_err() {
        Some(ARTIFACT_INVALID)
    } else if !probe(&next, &release.sha256) {
        Some(PROBE_FAILED)
    } else {
        None
    };
    if let Some(code) = refused {
        let _ = std::fs::remove_file(&next);
        entry.error_code = Some(code.into());
        write_journal(journal, &mut entry)?;
        return Ok(Err(code));
    }
    super::private_directory(journal)?;
    let previous = journal.join("previous");
    let previous_next = journal.join("previous.next");
    copy_executable(&config.binary, &previous_next)?;
    ensure!(
        super::sha256_file(&previous_next)? == previous_sha256,
        "runtime_update_previous_mismatch"
    );
    std::fs::rename(&previous_next, &previous)?;
    sync_parent(&previous)?;
    entry.phase = Phase::Swapped;
    write_journal(journal, &mut entry)?;
    std::fs::rename(&next, &config.binary)?;
    sync_parent(&config.binary)?;
    Ok(Ok(()))
}

#[derive(Serialize, Deserialize)]
struct Prepared {
    update_id: String,
    sha256: String,
    previous_sha256: String,
}
/// All executable copies and probes run on the low-priority staging path.
pub fn prepare_owned(
    config: &Config,
    journal: &Path,
    staged: &stage::Staged,
    own: &str,
) -> Result<()> {
    let next = next_path(&config.binary)?;
    copy_executable(&staged.binary, &next)?;
    verify::binary(&next, &staged.file.release)?;
    ensure!(probe(&next, &staged.file.release.sha256), PROBE_FAILED);
    super::private_directory(journal)?;
    let previous = journal.join("previous.next");
    copy_executable(&config.binary, &previous)?;
    copy_executable(&config.binary, &journal.join("rollback.ready"))?;
    ensure!(
        super::sha256_file(&previous)? == own,
        "runtime_update_previous_mismatch"
    );
    write_json(
        &journal.join("prepared.json"),
        &Prepared {
            update_id: staged.file.update_id.clone(),
            sha256: staged.file.release.sha256.clone(),
            previous_sha256: own.into(),
        },
    )
}
fn commit_owned(
    config: &Config,
    journal: &Path,
    staged: &stage::Staged,
    own: &str,
) -> Result<Option<PathBuf>> {
    let prepared: Prepared = super::read_json(&journal.join("prepared.json"))
        .ok_or_else(|| anyhow!("runtime_update_not_prepared"))?;
    ensure!(
        prepared.update_id == staged.file.update_id
            && prepared.sha256 == staged.file.release.sha256
            && prepared.previous_sha256 == own,
        "runtime_update_prepared_mismatch"
    );
    stage::write_pending(
        config,
        &stage::Pending {
            update_id: prepared.update_id.clone(),
            sha256: prepared.sha256.clone(),
            version: staged.file.release.version.clone(),
            previous_sha256: own.into(),
            requested_at: crate::now_ms(),
        },
    )?;
    std::fs::rename(journal.join("previous.next"), journal.join("previous"))?;
    let mut entry = Journal {
        version: 1,
        phase: Phase::Swapped,
        update_id: prepared.update_id,
        sha256: prepared.sha256,
        previous_sha256: own.into(),
        error_code: None,
        updated_at: 0,
    };
    write_journal(journal, &mut entry)?;
    std::fs::rename(next_path(&config.binary)?, &config.binary)?;
    sync_parent(&config.binary)?;
    Ok(Some(config.binary.clone()))
}

/// Root bases allow only this protected helper; prepare is unsupported on an
/// old helper and leaves the serving binary untouched until launcher backfill.
pub fn root_command(
    config: &Config,
    action: &str,
    staged: &stage::Staged,
    wait: Duration,
) -> Result<bool> {
    use std::os::unix::process::CommandExt;
    let mut command = Command::new("sudo");
    command
        .args(["-n", "env"])
        .arg(format!(
            "ZUSE_RUNTIME_UPDATE_DATA_DIR={}",
            config.root().display()
        ))
        .arg(format!(
            "ZUSE_RUNTIME_UPDATE_INSTALLED={}",
            config.binary.display()
        ))
        .args(["/usr/bin/python3", "-I", "-B", super::ROOT_HELPER, action])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    if matches!(action, "prepare" | "commit") {
        command
            .arg(&staged.file.release.sha256)
            .arg(&staged.file.update_id);
    }
    let mut child = command.spawn()?;
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status.success());
        }
        if started.elapsed() >= wait {
            // Stop the root helper too, rather than leaving a late swap behind.
            let _ = Command::new("sudo")
                .args(["-n", "kill", "-KILL", "--"])
                .arg(format!("-{}", child.id()))
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            let _ = child.kill();
            let _ = child.wait();
            return Err(anyhow!(SWAP_UNCONFIRMED));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub fn rollback_exec(config: &Config, staged: &stage::Staged) -> Result<()> {
    match &config.layout {
        Layout::Owned { journal } => {
            let mut entry = read_journal(journal).ok_or_else(|| anyhow!(SWAP_FAILED))?;
            std::fs::rename(journal.join("rollback.ready"), &config.binary)?;
            sync_parent(&config.binary)?;
            entry.phase = Phase::RolledBack;
            entry.error_code = Some("runtime_update_exec_failed".into());
            write_journal(journal, &mut entry)?;
        }
        Layout::Root { .. } => {
            write_json(
                &config.root().join("rollback.json"),
                &serde_json::json!({"sha256":staged.file.release.sha256,"updateId":staged.file.update_id}),
            )?;
            ensure!(
                root_command(config, "run", staged, Duration::from_secs(2))?,
                SWAP_FAILED
            );
        }
        Layout::Unsupported => {}
    }
    Ok(())
}

/// Restore `previous` over the binary and record `rolled-back`.
fn rollback(config: &Config, journal: &Path, entry: &mut Journal) -> Result<PathBuf> {
    let previous = journal.join("previous");
    ensure!(
        super::sha256_file(&previous)? == entry.previous_sha256,
        "runtime_update_previous_mismatch"
    );
    let next = next_path(&config.binary)?;
    copy_executable(&previous, &next)?;
    std::fs::rename(&next, &config.binary)?;
    sync_parent(&config.binary)?;
    entry.phase = Phase::RolledBack;
    entry.error_code = Some(ROLLED_BACK.into());
    write_journal(journal, entry)?;
    tracing::warn!(update = %entry.update_id, "runtime_update_rolled_back");
    Ok(config.binary.clone())
}

/// Owned layout, process start: a fresh swap enters probation; a second start
/// still in probation means the new runtime never became healthy → roll back.
pub fn start_recovery(config: &Config, journal: &Path, own: &str) -> Result<Option<PathBuf>> {
    let Some(mut entry) = read_journal(journal) else {
        return Ok(None);
    };
    match entry.phase {
        Phase::Swapped if own == entry.sha256 => {
            entry.phase = Phase::Probation;
            write_journal(journal, &mut entry)?;
        }
        Phase::Swapped if own == entry.previous_sha256 => {
            // Journal written, rename never happened.
            entry.phase = Phase::Failed;
            entry.error_code = Some(SWAP_FAILED.into());
            write_journal(journal, &mut entry)?;
        }
        // Its supervisor counts the starts and decides.
        Phase::Probation if own == entry.sha256 && ordered(config, own) => {}
        Phase::Probation if own == entry.sha256 => {
            return rollback(config, journal, &mut entry).map(Some);
        }
        Phase::Probation if own == entry.previous_sha256 => {
            entry.phase = Phase::RolledBack;
            entry.error_code = Some(ROLLED_BACK.into());
            write_journal(journal, &mut entry)?;
        }
        _ => {}
    }
    Ok(None)
}
#[cfg(unix)]
fn ordered(config: &Config, own: &str) -> bool {
    super::order::governs(config, own)
}
#[cfg(not(unix))]
fn ordered(_: &Config, _: &str) -> bool {
    false
}
pub fn commit_with(config: &Config, own: &str) -> Result<()> {
    if let Layout::Root { .. } = &config.layout {
        return root_commit(config, own);
    }
    let Layout::Owned { journal } = &config.layout else {
        return Ok(());
    };
    if let Some(mut entry) = read_journal(journal) {
        if entry.phase == Phase::Probation && entry.sha256 == own {
            entry.phase = Phase::Committed;
            write_journal(journal, &mut entry)?;
        }
    }
    Ok(())
}
pub fn commit_probation(config: &Config) -> Result<()> {
    if in_probation(config) {
        commit_with(config, &running_sha()?)?;
    }
    Ok(())
}
/// Cheap (no hashing): an owned journal in probation, or a root probation marker.
fn in_probation(config: &Config) -> bool {
    match &config.layout {
        Layout::Owned { journal } => {
            read_journal(journal).is_some_and(|j| j.phase == Phase::Probation)
        }
        Layout::Root { .. } => probation_path(config).is_file(),
        Layout::Unsupported => false,
    }
}
pub fn rollback_with(config: &Config, own: &str) -> Result<Option<PathBuf>> {
    if ordered(config, own) {
        return Ok(None);
    }
    if let Layout::Root { .. } = &config.layout {
        let Some(committed) = root_unproven(config, own) else {
            return Ok(None);
        };
        return root_rollback(config, &committed.update_id, own, ROOT_ROLLBACK_WAIT);
    }
    let Layout::Owned { journal } = &config.layout else {
        return Ok(None);
    };
    match read_journal(journal) {
        Some(mut entry) if entry.phase == Phase::Probation && entry.sha256 == own => {
            rollback(config, journal, &mut entry).map(Some)
        }
        _ => Ok(None),
    }
}
pub fn rollback_probation(config: &Config) -> Result<Option<PathBuf>> {
    if !in_probation(config) {
        return Ok(None);
    }
    rollback_with(config, &running_sha()?)
}

/// How long a failed start waits for the root helper to restore `previous`.
pub const ROOT_ROLLBACK_WAIT: Duration = Duration::from_secs(60);

/// `<data>/runtime-updates/healthy.json`: the release the root helper
/// installed passed its startup checks. The supervisor's watchdog reads it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Healthy {
    pub sha256: String,
    pub update_id: String,
    pub at: i64,
}
/// `<data>/runtime-updates/probation.json`: a root-installed release started
/// once and has not passed its startup checks yet.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RootProbation {
    pub sha256: String,
    pub update_id: String,
    pub started_at: i64,
}
/// `<data>/runtime-updates/rollback.json`, consumed by the root helper.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RollbackRequest {
    pub update_id: String,
    pub sha256: String,
}
pub fn healthy_path(config: &Config) -> PathBuf {
    config.root().join("healthy.json")
}
pub fn probation_path(config: &Config) -> PathBuf {
    config.root().join("probation.json")
}
pub fn rollback_path(config: &Config) -> PathBuf {
    config.root().join("rollback.json")
}
fn root_healthy(config: &Config, update_id: &str, sha256: &str) -> bool {
    read_json::<Healthy>(&healthy_path(config))
        .is_some_and(|h| h.sha256 == sha256 && h.update_id == update_id)
}
/// The root helper committed `own` and it has not yet proved healthy.
pub fn root_unproven(config: &Config, own: &str) -> Option<RootResult> {
    let Layout::Root { result } = &config.layout else {
        return None;
    };
    read_json::<RootResult>(result).filter(|r| {
        r.outcome == Outcome::Committed
            && r.sha256 == own
            && !root_healthy(config, &r.update_id, own)
    })
}
/// Cheap (no hashing): a committed root result that is not marked healthy.
pub(crate) fn root_maybe_unproven(config: &Config) -> bool {
    let Layout::Root { result } = &config.layout else {
        return false;
    };
    read_json::<RootResult>(result).is_some_and(|r| {
        r.outcome == Outcome::Committed && !root_healthy(config, &r.update_id, &r.sha256)
    })
}
/// Root layout, process start: the first start of a committed release enters
/// probation; a second start still in probation means it never became
/// healthy, so ask the helper to roll back.
pub fn root_start(config: &Config, own: &str, wait: Duration) -> Result<Option<PathBuf>> {
    let Some(committed) = root_unproven(config, own) else {
        return Ok(None);
    };
    let started_before = read_json::<RootProbation>(&probation_path(config))
        .is_some_and(|p| p.sha256 == own && p.update_id == committed.update_id);
    if started_before && !ordered(config, own) {
        let restored = root_rollback(config, &committed.update_id, own, wait)?;
        if restored.is_none() {
            // Not restored in time: withdraw, keep serving, retry next start.
            let _ = std::fs::remove_file(rollback_path(config));
        }
        return Ok(restored);
    }
    write_json(
        &probation_path(config),
        &RootProbation {
            sha256: own.into(),
            update_id: committed.update_id,
            started_at: crate::now_ms(),
        },
    )?;
    Ok(None)
}
/// The release in probation passed its startup checks.
fn root_commit(config: &Config, own: &str) -> Result<()> {
    if let Some(committed) = root_unproven(config, own) {
        write_json(
            &healthy_path(config),
            &Healthy {
                sha256: own.into(),
                update_id: committed.update_id,
                at: crate::now_ms(),
            },
        )?;
    }
    let _ = std::fs::remove_file(probation_path(config));
    Ok(())
}
/// Ask the root helper to restore `previous` and wait (bounded) for its
/// `rolled-back` result. Returns the binary to exec once restored.
pub fn root_rollback(
    config: &Config,
    update_id: &str,
    sha256: &str,
    wait: Duration,
) -> Result<Option<PathBuf>> {
    let Layout::Root { result } = &config.layout else {
        return Ok(None);
    };
    write_json(
        &rollback_path(config),
        &RollbackRequest {
            update_id: update_id.into(),
            sha256: sha256.into(),
        },
    )?;
    tracing::warn!(update = %update_id, "runtime_update_rollback_requested");
    let started = Instant::now();
    loop {
        match root_result(result, update_id).map(|r| r.outcome) {
            Some(Outcome::RolledBack) => {
                let _ = std::fs::remove_file(probation_path(config));
                return Ok(Some(config.binary.clone()));
            }
            Some(Outcome::Failed) => return Ok(None),
            _ if started.elapsed() >= wait => return Ok(None),
            _ => std::thread::sleep(Duration::from_millis(100)),
        }
    }
}

/// Root layout: record the pending swap, then ask the helper.
pub fn request_root(config: &Config, staged: &stage::Staged, previous_sha256: &str) -> Result<()> {
    let now = crate::now_ms();
    stage::write_pending(
        config,
        &stage::Pending {
            update_id: staged.file.update_id.clone(),
            sha256: staged.file.release.sha256.clone(),
            version: staged.file.release.version.clone(),
            previous_sha256: previous_sha256.into(),
            requested_at: now,
        },
    )?;
    stage::write_request(
        config,
        &stage::Request {
            sha256: staged.file.release.sha256.clone(),
            update_id: staged.file.update_id.clone(),
            requested_at: now,
        },
    )
}

/// What the helper (or our own journal) decided for a swap this runtime asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// The new release is installed; restart into it if not already running it.
    Installed,
    /// Nothing changed, or the previous runtime was restored.
    Refused {
        outcome: Outcome,
        code: String,
    },
    Undecided,
}
pub fn decision(config: &Config, pending: &stage::Pending) -> Decision {
    match &config.layout {
        Layout::Owned { journal } => match read_journal(journal) {
            Some(j) if j.update_id == pending.update_id => match j.phase {
                Phase::Swapped | Phase::Probation | Phase::Committed => Decision::Installed,
                Phase::RolledBack => Decision::Refused {
                    outcome: Outcome::RolledBack,
                    code: j.error_code.unwrap_or_else(|| ROLLED_BACK.into()),
                },
                Phase::Failed => Decision::Refused {
                    outcome: Outcome::Failed,
                    code: j.error_code.unwrap_or_else(|| SWAP_FAILED.into()),
                },
            },
            _ => Decision::Undecided,
        },
        Layout::Root { result } => match root_result(result, &pending.update_id) {
            Some(r) if r.outcome == Outcome::Committed && r.sha256 == pending.sha256 => {
                Decision::Installed
            }
            Some(r) if r.outcome == Outcome::Committed => Decision::Refused {
                outcome: Outcome::Failed,
                code: RESULT_MISMATCH.into(),
            },
            Some(r) => Decision::Refused {
                outcome: r.outcome,
                code: r.error_code.unwrap_or_else(|| {
                    if r.outcome == Outcome::RolledBack {
                        ROLLED_BACK.into()
                    } else {
                        SWAP_FAILED.into()
                    }
                }),
            },
            None => Decision::Undecided,
        },
        Layout::Unsupported => Decision::Undecided,
    }
}

/// What the serving runtime attests for `pending`, or `None` while undecided.
pub fn attestation_outcome(
    config: &Config,
    pending: &stage::Pending,
    own: &str,
) -> Option<(Outcome, Option<String>)> {
    match decision(config, pending) {
        Decision::Installed if own == pending.sha256 => {
            // Only after this runtime passed its startup checks.
            let healthy = match &config.layout {
                Layout::Owned { journal } => {
                    read_journal(journal).is_some_and(|j| j.phase == Phase::Committed)
                }
                Layout::Root { .. } => root_healthy(config, &pending.update_id, own),
                Layout::Unsupported => true,
            };
            healthy.then_some((Outcome::Committed, None))
        }
        // Installed on disk, but this process is still the old image.
        Decision::Installed => None,
        Decision::Refused { outcome, code } => Some((outcome, Some(code))),
        Decision::Undecided if crate::now_ms() - pending.requested_at > UNCONFIRMED_AFTER_MS => {
            Some((Outcome::Failed, Some(SWAP_UNCONFIRMED.into())))
        }
        Decision::Undecided => None,
    }
}

/// Install `staged` now. Returns the binary to exec, or `None` when nothing
/// was installed (the outcome is left for attestation). The caller has
/// already proved quiescence.
pub fn install(
    config: &Config,
    staged: &stage::Staged,
    own: &str,
    wait: Duration,
    cancelled: &dyn Fn() -> bool,
) -> Result<Option<PathBuf>> {
    match &config.layout {
        Layout::Unsupported => Ok(None),
        Layout::Owned { journal } => commit_owned(config, journal, staged, own),
        Layout::Root { .. } => {
            if Path::new(super::ROOT_HELPER).is_file() {
                stage::write_pending(
                    config,
                    &stage::Pending {
                        update_id: staged.file.update_id.clone(),
                        sha256: staged.file.release.sha256.clone(),
                        version: staged.file.release.version.clone(),
                        previous_sha256: own.into(),
                        requested_at: crate::now_ms(),
                    },
                )?;
                return Ok(
                    root_command(config, "commit", staged, wait)?.then(|| config.binary.clone())
                );
            }
            request_root(config, staged, own)?;
            let pending = stage::read_pending(config)
                .ok_or_else(|| anyhow!("runtime_update_pending_missing"))?;
            let started = Instant::now();
            while started.elapsed() < wait && !cancelled() {
                match decision(config, &pending) {
                    Decision::Installed => {
                        stage::remove_request(config);
                        return Ok(Some(config.binary.clone()));
                    }
                    Decision::Refused { code, .. } => {
                        tracing::warn!(%code, "runtime_update_not_installed");
                        stage::remove_request(config);
                        stage::discard(config, &pending.sha256);
                        return Ok(None);
                    }
                    Decision::Undecided => std::thread::sleep(Duration::from_millis(100)),
                }
            }
            // Withdraw the request so a late helper cannot restart a busy runtime.
            stage::remove_request(config);
            Ok(None)
        }
    }
}

/// Cold-boot boundary (before enrollment). Never downloads and never installs
/// a staged release: it only finishes or rolls back a swap that is already in
/// flight. A staged release is installed only after the server confirms it is
/// still this computer's target (see [`super::agent::Updater`]), so retiring a
/// release also stops computers that staged it before they slept.
pub fn cold_boot(config: &Config, own: &str, wait: Duration) -> Result<Option<PathBuf>> {
    if let Layout::Owned { journal } = &config.layout {
        if let Some(binary) = start_recovery(config, journal, own)? {
            return Ok(Some(binary));
        }
    }
    if let Layout::Root { .. } = &config.layout {
        if let Some(binary) = root_start(config, own, wait)? {
            return Ok(Some(binary));
        }
    }
    // A rejected release never waits for a confirmation it cannot get.
    if let Some(staged) = stage::latest(config) {
        if State::load(config)
            .rejected
            .contains(&staged.file.update_id)
        {
            stage::discard(config, &staged.file.release.sha256);
        }
    }
    Ok(None)
}
