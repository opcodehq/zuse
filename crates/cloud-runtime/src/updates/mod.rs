//! Moves this computer to the server-pinned runtime release without a new image.
//!
//! Contract: `zuse_protocol::cloud_runtime_updates`; design:
//! `internal-docs/cloud-runtime-updates.md`.
//!
//! ```text
//! poll ── UpdateOffer ──▶ verify signature + architecture (before download)
//!      ──▶ download (presigned, no bearer) ──▶ zstd ──▶ sha256 ──▶ stage
//! boundary (`now` once quiescent; a release staged before a cold start is
//! promoted to `now` once the server confirms it is still the target):
//!   root base   : write request.json ──▶ root helper verifies, renames, writes result.json
//!   owned binary: copy ──▶ verify ──▶ probe ──▶ journal ──▶ rename (keeps `previous`)
//! ──▶ exec the installed path ──▶ new runtime starts ──▶ attest once per update id
//! ```
//!
//! Files (all JSON written by write-temp-then-rename):
//! - `<data>/runtime-updates/staged/<sha256>/zuse-cloud-runtime` + `release.json`
//!   `{"release":SignedRelease,"signature","updateId"}`
//! - `<data>/runtime-updates/request.json` `{"sha256","updateId","requestedAt"}`
//!   (root bases only; consumed by the root helper)
//! - `<data>/runtime-updates/pending.json`: the swap this runtime asked for
//! - `<data>/runtime-updates/state.json`: attested and rejected update ids
//! - root result (read only): `/var/lib/zuse/runtime-update/result.json`
//! - root probation: `<data>/runtime-updates/probation.json` (first start of a
//!   committed release), `healthy.json` `{"sha256","updateId","at"}` once it
//!   passes its startup checks, and `rollback.json` `{"updateId","sha256"}`
//!   asking the root helper to restore `previous`. The resident supervisor
//!   also writes `rollback.json` when the new runtime dies before `healthy.json`.
//! - `order.json` (the supervisor's) and `proof.json` (this runtime's): an
//!   update with a standing order from the server; see [`order`]
//! - owned binary journal: `<binary>/../../runtime-update/journal.json` and
//!   `previous` (on Prized `~/.zuse/runtime-update/`).
use anyhow::{Result, ensure};
use ed25519_dalek::VerifyingKey;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::path::{Path, PathBuf};

pub mod agent;
pub(crate) mod checks;
pub(crate) mod launcher;
#[cfg(unix)]
pub mod order;
pub mod retry;
pub mod stage;
pub mod swap;
pub mod verify;
pub(crate) mod wake;

pub use agent::{Activity, Ready, Updater};

pub const ARTIFACT_INVALID: &str = "runtime_update_artifact_invalid";
pub const DOWNLOAD_FAILED: &str = "runtime_update_download_failed";
pub const STORAGE_INCOMPATIBLE: &str = "runtime_update_storage_incompatible";
pub const PROBE_FAILED: &str = "runtime_update_probe_failed";
pub const ROLLED_BACK: &str = "runtime_update_rolled_back";
pub const SWAP_FAILED: &str = "runtime_update_swap_failed";
pub const SWAP_UNCONFIRMED: &str = "runtime_update_swap_unconfirmed";
pub const RESULT_MISMATCH: &str = "runtime_update_result_mismatch";
/// This computer has neither an owned binary nor the root helper.
pub const UNAVAILABLE: &str = "runtime_update_unavailable";

/// Root helper installed by bases that support in-place updates.
pub const ROOT_HELPER: &str = "/usr/local/libexec/zuse/runtime-update.py";
/// World-readable outcome the root helper writes after each request.
pub const ROOT_RESULT: &str = "/var/lib/zuse/runtime-update/result.json";

/// How this computer replaces its runtime binary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Layout {
    /// The binary is root-owned; a root helper performs the rename.
    Root { result: PathBuf },
    /// The binary and its directory belong to this user (Prized); the runtime
    /// swaps it itself and keeps its own journal.
    Owned { journal: PathBuf },
    /// Neither: this computer cannot update in place.
    Unsupported,
}

#[derive(Clone)]
pub struct Config {
    /// `ZUSE_USER_DATA`; the staging root is `<data>/runtime-updates`.
    pub data: PathBuf,
    /// The installed runtime path (captured before any swap).
    pub binary: PathBuf,
    pub layout: Layout,
    pub verifying_key: VerifyingKey,
    pub architecture: String,
}
impl Config {
    /// The running binary, its layout, and the production release key.
    pub fn detect(data: &Path) -> Result<Self> {
        let binary = std::env::current_exe()?;
        Ok(Self {
            data: data.into(),
            layout: detect_layout(&binary, Path::new(ROOT_HELPER), Path::new(ROOT_RESULT)),
            binary,
            verifying_key: verify::release_key(
                zuse_protocol::cloud_runtime_updates::RELEASE_SIGNING_PUBLIC_KEY,
            )?,
            architecture: std::env::consts::ARCH.into(),
        })
    }
    pub fn root(&self) -> PathBuf {
        self.data.join("runtime-updates")
    }
}

/// Owned (writable binary and directory) wins; otherwise a root helper must exist.
pub fn detect_layout(binary: &Path, helper: &Path, result: &Path) -> Layout {
    use std::os::unix::fs::MetadataExt;
    let owned = binary
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.uid() == unsafe { libc::geteuid() })
        && binary.parent().is_some_and(writable_directory);
    if owned {
        if let Some(root) = binary.parent().and_then(Path::parent) {
            return Layout::Owned {
                journal: root.join("runtime-update"),
            };
        }
    }
    if helper.is_file() {
        return Layout::Root {
            result: result.into(),
        };
    }
    Layout::Unsupported
}
fn writable_directory(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    unsafe { libc::access(path.as_ptr(), libc::W_OK | libc::X_OK) == 0 }
}

pub(crate) fn sha256_file(path: &Path) -> Result<String> {
    crate::capabilities::binary_sha256(path)
}
pub(crate) fn valid_sha(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}
/// The root helper's update id alphabet (`SAFE` in runtime-update.py); never
/// a path separator or `..` alone.
pub(crate) fn valid_update_id(value: &str) -> bool {
    (1..=160).contains(&value.len())
        && value != "."
        && value != ".."
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-'))
}
pub(crate) fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() > 64 * 1024 {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}
pub(crate) fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    if let Some(parent) = path.parent() {
        private_directory(parent)?;
    }
    crate::identity::atomic_write(path, &serde_json::to_vec(value)?)
}
pub(crate) fn private_directory(path: &Path) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)?;
    ensure!(path.is_dir(), "runtime_update_directory_invalid");
    Ok(())
}

/// Ids this runtime already attested (never repeated) or refused (never retried).
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct State {
    #[serde(default)]
    pub attested: Vec<String>,
    #[serde(default)]
    pub rejected: Vec<String>,
    #[serde(default)]
    pub rejected_urls: Vec<String>,
}
impl State {
    pub fn load(config: &Config) -> Self {
        read_json(&config.root().join("state.json")).unwrap_or_default()
    }
    pub fn save(&self, config: &Config) -> Result<()> {
        write_json(&config.root().join("state.json"), self)
    }
    pub fn push(list: &mut Vec<String>, value: &str) {
        if !list.iter().any(|v| v == value) {
            list.push(value.into());
        }
        let excess = list.len().saturating_sub(32);
        list.drain(..excess);
    }
}

/// Set by a swap that installed a new binary; `main` execs it after a clean shutdown.
static EXEC: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);
pub fn request_exec(binary: PathBuf) {
    *EXEC
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(binary);
}
pub fn take_exec() -> Option<PathBuf> {
    EXEC.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
}

/// The image's launcher (`infra/cloud/launch-runtime.sh`) on root bases. It
/// runs the harness gate (`harness-release.py exec`) before it execs the binary.
pub const LAUNCHER: &str = "/usr/local/lib/zuse/launch-rust-runtime-core";
/// The same launcher on Home bases, relative to the install root `R`
/// (`R/bin/zuse-cloud-runtime`, `R/lib/launch-rust-runtime`; see
/// `infra/cloud/prized-base/install.sh`).
const HOME_LAUNCHER: &str = "lib/launch-rust-runtime";

/// The launcher installed next to `binary`, by the computer's layout.
pub fn launcher_for(binary: &Path) -> PathBuf {
    if binary.starts_with("/usr/local/bin") {
        return PathBuf::from(LAUNCHER);
    }
    binary
        .parent()
        .and_then(Path::parent)
        .map_or_else(|| PathBuf::from(LAUNCHER), |root| root.join(HOME_LAUNCHER))
}
/// What the launcher needs to start a runtime again without new arguments.
const LAUNCH_ENV: [&str; 4] = [
    "ZUSE_CLOUD_WORKSPACE_ID",
    "ZUSE_API_URL",
    "ZUSE_RUNTIME_GENERATION",
    "ZUSE_STORAGE_INCARNATION_ID",
];

/// Replace this process with `binary`, so the resident supervisor still owns
/// the same child. Returns only on failure. For a process that serves nothing
/// any more: its runtime is gone, so ending its children here is seen by no one.
pub fn exec(binary: &Path) -> std::io::Error {
    end_children();
    exec_with_swap(binary, None)
}
/// Replace the serving process. Its threads run until the replacement, so it
/// ends no agent: a turn would see its agent die and record that it failed,
/// and close the question the update carries. The agents are held still, so
/// they do not act on their closed input either, and the program that takes
/// over ends them ([`end_children`]). When this returns, the old program goes
/// on with its agents.
pub fn exec_after_swap(binary: &Path, token: &str) -> std::io::Error {
    #[cfg(target_os = "linux")]
    let held = hold_descendants();
    let error = exec_with_swap(binary, Some(token));
    #[cfg(target_os = "linux")]
    signal_held(&held, libc::SIGCONT);
    error
}
fn exec_with_swap(binary: &Path, token: Option<&str>) -> std::io::Error {
    use std::os::unix::process::CommandExt;
    let mut command = restart_command(binary, &launcher_for(binary), &|name| {
        std::env::var_os(name)
    });
    if let Some(token) = token {
        command.env("ZUSE_UPDATE_SWAP_TOKEN", token);
    }
    tracing::info!(binary = %binary.display(), launcher = command.get_program() != binary.as_os_str(), "Restarting into the updated runtime");
    let error = command.exec();
    // `exec` makes a write to a closed pipe end the process, as a new program
    // expects. This one goes on, and must survive an agent that closed its pipe.
    // SAFETY: setting a signal to ignored installs no handler.
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_IGN) };
    error
}

/// How to restart into `binary`.
///
/// A runtime the image's launcher started restarts through that launcher, so
/// the new binary passes the same harness gate a cold launch applies. A
/// binary the gate refuses then fails right here, during probation, and is
/// rolled back to the previous one, instead of serving until the computer's
/// next cold launch and failing every launch after it (2026-11-24). Any
/// other runtime execs `binary` directly with its own arguments.
pub fn restart_command(
    binary: &Path,
    launcher: &Path,
    var: &dyn Fn(&str) -> Option<std::ffi::OsString>,
) -> std::process::Command {
    use std::os::unix::process::CommandExt;
    let token = var("ZUSE_RUNTIME_BOOT_TOKEN_FILE");
    // Identity is already stored; a consumed boot token file must not block restart.
    let token_consumed = token.as_ref().is_some_and(|p| !Path::new(p).is_file());
    let via_launcher = var("ZUSE_HARNESS_ROOT").is_some_and(|v| !v.is_empty())
        && launcher.symlink_metadata().is_ok_and(|m| m.is_file())
        && LAUNCH_ENV
            .iter()
            .all(|name| var(name).is_some_and(|v| !v.is_empty()));
    let retained = var("ZUSE_RUNTIME_RETAINED").is_some_and(|v| v == "true")
        || token.is_none()
        || token_consumed;
    let identity_stored = var("ZUSE_USER_DATA")
        .is_some_and(|d| Path::new(&d).join("cloud-runtime-identity.json").is_file());
    if via_launcher && (!retained || identity_stored) {
        let mut command = std::process::Command::new(launcher);
        command
            .arg("--foreground")
            .env("ZUSE_RUNTIME_BINARY", binary);
        if retained {
            command
                .env("ZUSE_RUNTIME_RETAINED", "true")
                .env_remove("ZUSE_RUNTIME_BOOT_TOKEN_FILE");
        }
        return command;
    }
    let mut args = std::env::args_os();
    let mut command = std::process::Command::new(binary);
    if let Some(first) = args.next() {
        command.arg0(first);
    }
    command.args(args);
    if token_consumed {
        command.env_remove("ZUSE_RUNTIME_BOOT_TOKEN_FILE");
    }
    command
}
/// End everything this process started that is still attached to it, helpers
/// of its agents included. A program that just took over a swapped process
/// calls it before it starts anything: whatever runs then belonged to the
/// program it replaced. Should it die first, the supervisor ends them before
/// it starts the runtime again (`retire_owned`).
pub fn end_children() {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: collects children that ended already; nobody else waits yet.
        while unsafe { libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) } > 0 {}
        // Held first, or a helper would lose its parent and be missed.
        let held = hold_descendants();
        signal_held(&held, libc::SIGKILL);
        // Collected aside: a child stuck in the kernel must not hold the start.
        if !held.is_empty() {
            std::thread::spawn(move || {
                for process in held {
                    // SAFETY: waits only for this process's own children.
                    unsafe { libc::waitpid(process.pid, std::ptr::null_mut(), 0) };
                }
            });
        }
    }
}

/// A process by its number and start time: numbers are used again.
#[cfg(target_os = "linux")]
struct Held {
    pid: i32,
    start: String,
}
/// When a running process started, and whether it is on a terminal.
#[cfg(target_os = "linux")]
fn running(pid: i32) -> Option<(String, bool)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let fields: Vec<&str> = stat.rsplit_once(") ")?.1.split(' ').collect();
    (fields[0] != "Z").then_some((fields.get(19)?.to_string(), *fields.get(4)? != "0"))
}
/// Stop this process's descendants, parents first, so none starts another one
/// unseen. Of a terminal only the shell: what a person left running behind it
/// is not ours to end.
#[cfg(target_os = "linux")]
fn hold_descendants() -> Vec<Held> {
    let mut held = Vec::new();
    let mut parents = vec![std::process::id() as i32];
    while let Some(parent) = parents.pop() {
        let Ok(tasks) = std::fs::read_dir(format!("/proc/{parent}/task")) else {
            continue;
        };
        for task in tasks.flatten() {
            let Ok(children) = std::fs::read_to_string(task.path().join("children")) else {
                continue;
            };
            for pid in children.split_whitespace().filter_map(|p| p.parse().ok()) {
                let Some((start, terminal)) = running(pid) else {
                    continue;
                };
                let child = [Held { pid, start }];
                signal_held(&child, libc::SIGSTOP);
                held.extend(child);
                if !terminal {
                    parents.push(pid);
                }
            }
        }
    }
    held
}
/// Children before their parents: while its parent is held, nobody collects a
/// process that ended, so its number stays its own.
#[cfg(target_os = "linux")]
fn signal_held(held: &[Held], signal: i32) {
    for Held { pid, start } in held.iter().rev() {
        if running(*pid).is_some_and(|(now, _)| now == *start) {
            // SAFETY: only takes numbers, of a process just recognized.
            unsafe { libc::kill(*pid, signal) };
        }
    }
}

/// Cold-boot boundary, before enrollment: finish or roll back a swap already
/// in flight. A staged release is never installed here (the server has not
/// confirmed it yet); see [`swap::cold_boot`]. Returns the binary to exec when
/// this process must restart.
pub fn cold_boot(data: &Path) -> Option<PathBuf> {
    let _ = DATA.set(data.into());
    let config = Config::detect(data).ok()?;
    let journal = matches!(&config.layout, Layout::Owned { journal }
        if journal.join("journal.json").is_file())
        || swap::root_maybe_unproven(&config);
    // Hash this binary only when there is something to decide.
    if !journal && stage::latest(&config).is_none() {
        return None;
    }
    let result = swap::running_sha().and_then(|own| {
        #[cfg(unix)]
        if order::governs(&config, &own) {
            let _ = ORDERED.set(());
            stage(order::Stage::Started);
        }
        swap::cold_boot(&config, &own, std::time::Duration::from_secs(20))
    });
    match result {
        Ok(next) => next,
        Err(error) => {
            tracing::warn!(%error, "runtime_update_cold_boot_skipped");
            None
        }
    }
}
/// Data directory of the serving process, recorded at cold boot.
static DATA: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// This start is one the supervisor holds a standing order for.
static ORDERED: std::sync::OnceLock<()> = std::sync::OnceLock::new();

/// Tells the supervisor how far this start got. Before the proof only for a
/// start it holds an order for: a new computer's store accepts no other file
/// in the data directory until it is enrolled.
#[cfg(unix)]
fn stage(stage: order::Stage) {
    let wanted = ORDERED.get().is_some()
        || stage == order::Stage::Proven && order::supervisor_carries_out_orders();
    let Some(config) = DATA
        .get()
        .filter(|_| wanted)
        .and_then(|data| Config::detect(data).ok())
    else {
        return;
    };
    if let Err(error) = order::write_stage(&config, stage) {
        tracing::warn!(%error, "runtime_update_stage_not_written");
    }
}
/// Whether the server can be reached, while this start waits for it.
#[cfg(unix)]
pub fn waiting_for_server(waiting: bool) {
    stage(if waiting {
        order::Stage::WaitingForServer
    } else {
        order::Stage::Started
    });
}
/// Storage and local socket are open: everything this version can show
/// without the server. An update with an order is kept from here on.
#[cfg(unix)]
pub fn locally_proven() {
    if ORDERED.get().is_some() {
        startup_healthy();
    }
    stage(order::Stage::Proven);
}

/// The runtime passed its startup checks: an owned swap in probation commits.
pub fn startup_healthy() {
    let Some(config) = DATA.get().and_then(|data| Config::detect(data).ok()) else {
        return;
    };
    if let Err(error) = swap::commit_probation(&config) {
        tracing::warn!(%error, "runtime_update_commit_failed");
    }
}

/// The runtime failed before its startup checks passed: restore `previous`
/// if this start was an owned swap's probation. Returns the binary to exec.
pub fn failed_start() -> Option<PathBuf> {
    let config = Config::detect(DATA.get()?).ok()?;
    swap::rollback_probation(&config).ok().flatten()
}

/// The watched runtime credential once it is usable. On wake the watch still
/// holds the credential from before the sleep until renewal publishes the next
/// one; a poll sent with it is refused (`credential_expired`) and only adds a
/// warning on the server. Background pollers wait here instead, as
/// `Pinned::current` skips expired credentials for calls. `None` when
/// cancelled or when the watch closed.
pub(crate) async fn usable_credential(
    boot: &tokio::sync::watch::Receiver<zuse_protocol::cloud::CloudRuntimeBootstrap>,
    cancel: &tokio_util::sync::CancellationToken,
) -> Option<zuse_protocol::cloud::CloudRuntimeBootstrap> {
    let mut boot = boot.clone();
    loop {
        let current = boot.borrow_and_update().clone();
        if current.runtime_credential_expires_at > crate::now_ms() {
            return Some(current);
        }
        tokio::select! {
            _ = cancel.cancelled() => return None,
            changed = boot.changed() => changed.ok()?,
        }
    }
}

#[cfg(test)]
mod tests;
