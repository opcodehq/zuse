//! Journal first checkout selection under the caller-held lifetime runtime data lock.
use crate::identity::atomic_write;
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    net::ToSocketAddrs,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
pub mod git_output;
mod leftover_locks;
use git_output::GitFailure;
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CheckoutPlan {
    #[serde(default, skip_serializing_if = "is_false")]
    pub fetch_remote: bool,
    pub branch: String,
    pub base_ref: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_path: Option<std::path::PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository_url: Option<String>,
}
fn is_false(value: &bool) -> bool {
    !*value
}
/// Read the journaled source, not HEAD (which an agent or user may already have advanced).
pub fn prepared_source(directory: &Path, workspace: &str, incarnation: &str) -> Result<String> {
    let journal: Journal = serde_json::from_slice(&std::fs::read(
        directory.join("rust-repository-ready.json"),
    )?)?;
    ensure!(
        journal.ready
            && journal.version == 1
            && journal.workspace == workspace
            && journal.incarnation == incarnation
            && matches!(journal.base_commit.len(), 40 | 64)
            && journal.base_commit.bytes().all(|b| b.is_ascii_hexdigit()),
        "runtime_repository_receipt_invalid"
    );
    Ok(journal.base_commit)
}
/// Whether this checkout already finished preparation for exactly this
/// workspace, storage and plan. A restart of such a computer has nothing to
/// prepare, so it must not ask GitHub again: a refused grant there used to
/// fail the restart of a computer that was fine (2026-12-10).
pub fn already_prepared(
    directory: &Path,
    checkout: &Path,
    workspace: &str,
    incarnation: &str,
    plan: &CheckoutPlan,
) -> bool {
    let Ok(bytes) = std::fs::read(directory.join("rust-repository-ready.json")) else {
        return false;
    };
    let Ok(journal) = serde_json::from_slice::<Journal>(&bytes) else {
        return false;
    };
    let Ok(checkout) = std::fs::canonicalize(checkout) else {
        return false;
    };
    journal.ready
        && journal.version == 1
        && journal.workspace == workspace
        && journal.incarnation == incarnation
        && journal.checkout == checkout.to_string_lossy()
        && journal.plan == *plan
}
/// Where a prepared checkout came from.
#[cfg(feature = "engine")]
pub(crate) struct Source {
    pub url: String,
    pub base_ref: String,
}
#[cfg(feature = "engine")]
pub(crate) fn ready_source(directory: &Path, checkout: &Path) -> Option<Source> {
    let bytes = std::fs::read(directory.join("rust-repository-ready.json")).ok()?;
    let journal: Journal = serde_json::from_slice(&bytes).ok()?;
    let url = journal
        .plan
        .repository_url
        .filter(|url| valid_repository_url(url))?;
    (journal.ready && journal.version == 1 && journal.checkout == checkout.to_string_lossy()).then(
        || Source {
            url,
            base_ref: journal.plan.base_ref,
        },
    )
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Journal {
    version: u8,
    workspace: String,
    incarnation: String,
    checkout: String,
    plan: CheckoutPlan,
    base_commit: String,
    ready: bool,
}
fn git(root: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .stdin(Stdio::null())
        .output()?;
    if !output.status.success() {
        return Err(
            GitFailure::new("runtime_repository_command_failed", &output.stderr, &[]).into(),
        );
    }
    ensure!(
        output.stdout.len() <= 1024 * 1024,
        "runtime_repository_output_too_large"
    );
    Ok(String::from_utf8(output.stdout)?.trim().to_owned())
}
pub fn prepare(
    directory: &Path,
    checkout: &Path,
    workspace: &str,
    incarnation: &str,
    plan: &CheckoutPlan,
) -> Result<()> {
    prepare_with_fetch(
        directory,
        checkout,
        workspace,
        incarnation,
        plan,
        &fetch_remote,
        &plain_sleep,
    )
}
fn plain_sleep(delay: Duration) -> Result<()> {
    std::thread::sleep(delay);
    Ok(())
}
/// The helper contains only a runtime executable/socket path. Credentials are
/// delivered over its private pipe, never appended to this command or URL.
pub fn prepare_authenticated(
    directory: &Path,
    checkout: &Path,
    workspace: &str,
    incarnation: &str,
    plan: &CheckoutPlan,
    helper: &str,
) -> Result<()> {
    prepare_with_fetch(
        directory,
        checkout,
        workspace,
        incarnation,
        plan,
        &|root, plan| fetch_remote_with_helper(root, plan, Some(helper)),
        &plain_sleep,
    )
}
/// Keep the blocking checkout worker owned until any cancelled fetch has been
/// killed and reaped, so Stop cannot leave Git writing after preparation exits.
pub fn prepare_cancellable(
    directory: &Path,
    checkout: &Path,
    workspace: &str,
    incarnation: &str,
    plan: &CheckoutPlan,
    helper: Option<&str>,
    cancel: &tokio_util::sync::CancellationToken,
) -> Result<()> {
    ensure!(!cancel.is_cancelled(), "runtime_repository_fetch_cancelled");
    let sleep = |delay| cancellable_sleep(delay, cancel);
    if install_pending(directory, plan) {
        // A new computer can run this before its DNS is up; give the network a
        // short, bounded moment instead of failing the first fetch.
        wait_for_github(NETWORK_READY_DEADLINE, &github_resolves, &sleep)?;
    }
    prepare_with_fetch(
        directory,
        checkout,
        workspace,
        incarnation,
        plan,
        &|root, plan| fetch_remote_with_helper_cancellable(root, plan, helper, Some(cancel)),
        &sleep,
    )
}
/// Brings back what an archived chat's backup left to GitHub. Nothing to do
/// for a checkout that is complete.
#[cfg(feature = "engine")]
pub fn put_back_saved(
    home: &Path,
    checkout: &Path,
    helper: Option<&str>,
    cancel: &tokio_util::sync::CancellationToken,
) -> Result<()> {
    if !crate::saved_checkout::pending(home) {
        return Ok(());
    }
    let saved = crate::saved_checkout::directory(home);
    let sleep = |delay| cancellable_sleep(delay, cancel);
    wait_for_github(NETWORK_READY_DEADLINE, &github_resolves, &sleep)?;
    let fetch = |folder: &Path, args: &[&str], input: &[u8]| {
        let mut command = signed_in_git(helper)?;
        command
            .arg("--git-dir")
            .arg(folder)
            // It asks for exact objects; what is here needs no comparing.
            .args(["-c", "fetch.negotiationAlgorithm=noop"])
            .args(["fetch", "--quiet", "--no-tags", "--no-write-fetch-head"])
            .args(["--recurse-submodules=no", "--filter=blob:none"])
            .args(args);
        run_fetch(command, input, Some(cancel), SAVED_FETCH_LIMIT)
    };
    retry_network(NETWORK_RETRY_BUDGET, &sleep, || {
        crate::saved_checkout::put_back(&saved, checkout, &fetch)
    })
}
/// One fetch may bring every file of a large repository.
#[cfg(feature = "engine")]
const SAVED_FETCH_LIMIT: Duration = Duration::from_secs(10 * 60);
fn cancellable_sleep(delay: Duration, cancel: &tokio_util::sync::CancellationToken) -> Result<()> {
    let until = Instant::now() + delay;
    while Instant::now() < until {
        ensure!(!cancel.is_cancelled(), "runtime_repository_fetch_cancelled");
        std::thread::sleep(Duration::from_millis(50).min(until - Instant::now()));
    }
    Ok(())
}
fn github_resolves() -> bool {
    ("github.com", 443)
        .to_socket_addrs()
        .is_ok_and(|mut addresses| addresses.next().is_some())
}
/// The longest a new checkout keeps retrying transient network failures
/// (1 s, 2 s, 4 s … capped at 16 s between attempts) before reporting one.
pub const NETWORK_RETRY_BUDGET: Duration = Duration::from_secs(90);
/// The longest preparation waits for github.com to resolve before its first
/// fetch. Never a gate: the fetch runs (and retries) either way.
pub const NETWORK_READY_DEADLINE: Duration = Duration::from_secs(30);
const NETWORK_RETRY_MAX_DELAY: Duration = Duration::from_secs(16);

/// Whether a repository step failed only because GitHub was unreachable.
pub fn transient_network(error: &anyhow::Error) -> bool {
    git_output::failure_stderr(error)
        .is_some_and(zuse_protocol::cloud_computers::repository_network_failure)
}

fn install_pending(directory: &Path, plan: &CheckoutPlan) -> bool {
    (plan.cache_path.is_some() || plan.fetch_remote)
        && !directory.join("rust-repository-ready.json").exists()
}

/// Polls `resolves` until it succeeds or `deadline` passes. Returns whether
/// the network looked ready; only cancellation is an error.
fn wait_for_github(
    deadline: Duration,
    resolves: &dyn Fn() -> bool,
    sleep: &dyn Fn(Duration) -> Result<()>,
) -> Result<bool> {
    let step = Duration::from_millis(250);
    let mut waited = Duration::ZERO;
    let started = Instant::now();
    loop {
        if resolves() {
            if !waited.is_zero() {
                tracing::info!(
                    waited_ms = started.elapsed().as_millis() as u64,
                    "Cloud network ready for repository preparation"
                );
            }
            return Ok(true);
        }
        if waited.max(started.elapsed()) >= deadline {
            tracing::warn!(
                waited_ms = started.elapsed().as_millis() as u64,
                "github.com still does not resolve; preparing the repository anyway"
            );
            return Ok(false);
        }
        sleep(step)?;
        waited += step;
    }
}

/// Runs `attempt` again after transient network failures, with exponential
/// backoff, until it succeeds, fails another way, or `budget` is spent. Time
/// spent counts both the wall clock and the requested delays, so the budget
/// holds even when `sleep` returns early.
fn retry_network<T>(
    budget: Duration,
    sleep: &dyn Fn(Duration) -> Result<()>,
    mut attempt: impl FnMut() -> Result<T>,
) -> Result<T> {
    let started = Instant::now();
    let mut waited = Duration::ZERO;
    let mut delay = Duration::from_secs(1);
    let mut attempts = 1u32;
    loop {
        match attempt() {
            Ok(value) => {
                if attempts > 1 {
                    tracing::info!(
                        attempts,
                        "Cloud repository preparation recovered after a network failure"
                    );
                }
                return Ok(value);
            }
            Err(error)
                if transient_network(&error) && waited.max(started.elapsed()) + delay <= budget =>
            {
                tracing::warn!(
                    attempts,
                    retry_in_ms = delay.as_millis() as u64,
                    stderr = git_output::failure_stderr(&error).unwrap_or_default(),
                    "Cloud repository preparation could not reach GitHub; retrying"
                );
                sleep(delay)?;
                waited += delay;
                delay = (delay * 2).min(NETWORK_RETRY_MAX_DELAY);
                attempts += 1;
            }
            Err(error) => return Err(error),
        }
    }
}
fn prepare_with_fetch(
    directory: &Path,
    checkout: &Path,
    workspace: &str,
    incarnation: &str,
    plan: &CheckoutPlan,
    fetch: &dyn Fn(&Path, &CheckoutPlan) -> Result<String>,
    sleep: &dyn Fn(Duration) -> Result<()>,
) -> Result<()> {
    prepare_with(
        directory,
        checkout,
        workspace,
        incarnation,
        plan,
        fetch,
        sleep,
        &leftover_locks::git_running,
    )
}
#[allow(clippy::too_many_arguments)]
fn prepare_with(
    directory: &Path,
    checkout: &Path,
    workspace: &str,
    incarnation: &str,
    plan: &CheckoutPlan,
    fetch: &dyn Fn(&Path, &CheckoutPlan) -> Result<String>,
    sleep: &dyn Fn(Duration) -> Result<()>,
    git_running: &dyn Fn() -> bool,
) -> Result<()> {
    if install_pending(directory, plan) {
        // A failed attempt removes its private staging checkout before the
        // install receipt exists, so each retry starts from a clean slate.
        retry_network(NETWORK_RETRY_BUDGET, sleep, || {
            install_cached_checkout(directory, checkout, workspace, incarnation, plan, fetch)
        })?;
    }
    let checkout = std::fs::canonicalize(checkout)?;
    let root = git(&checkout, &["rev-parse", "--show-toplevel"])?;
    ensure!(
        std::fs::canonicalize(root)? == checkout,
        "runtime_repository_root_mismatch"
    );
    let marker = directory.join("rust-repository-ready.json");
    let prior = match std::fs::read(&marker) {
        Ok(bytes) => Some(serde_json::from_slice::<Journal>(&bytes)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    let mut journal = if let Some(prior) = prior {
        ensure!(
            prior.version == 1
                && prior.workspace == workspace
                && prior.incarnation == incarnation
                && prior.checkout == checkout.to_string_lossy()
                && prior.plan == *plan,
            "runtime_repository_identity_mismatch"
        );
        if prior.ready {
            return Ok(());
        }
        // An earlier attempt got this far and didn't finish.
        leftover_locks::clear(&checkout, &plan.branch, git_running, sleep)?;
        prior
    } else {
        git(&checkout, &["check-ref-format", "--branch", &plan.branch])?;
        ensure!(
            !plan.base_ref.starts_with('-') && !plan.base_ref.contains('\0'),
            "runtime_repository_ref_invalid"
        );
        let base = git(
            &checkout,
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!(
                    "{}^{{commit}}",
                    if plan.fetch_remote {
                        "refs/zuse/requested-source"
                    } else {
                        &plan.base_ref
                    }
                ),
            ],
        )?;
        let journal = Journal {
            version: 1,
            workspace: workspace.into(),
            incarnation: incarnation.into(),
            checkout: checkout.to_string_lossy().into(),
            plan: plan.clone(),
            base_commit: base,
            ready: false,
        };
        atomic_write(&marker, &serde_json::to_vec(&journal)?)?;
        journal
    };
    ensure!(
        git(
            &checkout,
            &["status", "--porcelain", "--untracked-files=normal"]
        )?
        .is_empty(),
        "runtime_repository_checkout_not_clean"
    );
    let reference = format!("refs/heads/{}", plan.branch);
    let existing = Command::new("git")
        .arg("-C")
        .arg(&checkout)
        .args(["rev-parse", "--verify", "--quiet", &reference])
        .stdin(Stdio::null())
        .output()?;
    if existing.status.success() {
        ensure!(
            String::from_utf8(existing.stdout)?.trim() == journal.base_commit,
            "runtime_repository_branch_occupied"
        );
        git(&checkout, &["switch", "--", &plan.branch])?;
    } else if existing.status.code() == Some(1) {
        git(
            &checkout,
            &["switch", "-c", &plan.branch, &journal.base_commit],
        )?;
    } else {
        bail!("runtime_repository_command_failed");
    }
    journal.ready = true;
    atomic_write(&marker, &serde_json::to_vec(&journal)?)?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    fn repository() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let checkout = root.path().join("checkout");
        let data = root.path().join("data");
        std::fs::create_dir(&checkout).unwrap();
        std::fs::create_dir(&data).unwrap();
        git(&checkout, &["init", "--initial-branch=main"]).unwrap();
        git(
            &checkout,
            &["config", "user.email", "fixture@example.invalid"],
        )
        .unwrap();
        git(&checkout, &["config", "user.name", "Fixture"]).unwrap();
        std::fs::write(checkout.join("tracked"), "original").unwrap();
        git(&checkout, &["add", "tracked"]).unwrap();
        git(&checkout, &["commit", "-m", "Original"]).unwrap();
        (root, checkout, data)
    }
    #[test]
    fn reopening_preserves_advanced_branch_and_changed_bytes() {
        let (_root, checkout, data) = repository();
        let _lock = crate::DataLock::acquire(&data, None).unwrap();
        let plan = CheckoutPlan {
            fetch_remote: false,
            branch: "cloud/feature".into(),
            base_ref: "main".into(),
            cache_path: None,
            source_commit: None,
            repository_url: None,
        };
        prepare(&data, &checkout, "workspace", "storage", &plan).unwrap();
        std::fs::write(checkout.join("tracked"), "advanced").unwrap();
        git(&checkout, &["commit", "-am", "Advanced"]).unwrap();
        let head = git(&checkout, &["rev-parse", "HEAD"]).unwrap();
        std::fs::write(checkout.join("tracked"), "working changes").unwrap();
        std::fs::write(checkout.join("untracked"), "new bytes").unwrap();
        prepare(&data, &checkout, "workspace", "storage", &plan).unwrap();
        assert_eq!(git(&checkout, &["rev-parse", "HEAD"]).unwrap(), head);
        assert_eq!(
            std::fs::read_to_string(checkout.join("tracked")).unwrap(),
            "working changes"
        );
        assert!(checkout.join("untracked").exists());
        assert!(prepare(&data, &checkout, "different-workspace", "storage", &plan).is_err());
    }
    /// A git that holds the index lock until it is killed: a commit waiting
    /// for its editor.
    #[cfg(unix)]
    fn hold_index_lock(checkout: &Path) -> std::process::Child {
        use std::os::unix::process::CommandExt;
        let child = Command::new("git")
            .arg("-C")
            .arg(checkout)
            .args(["commit", "--all", "--allow-empty"])
            .env("GIT_EDITOR", "sleep 600 #")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .unwrap();
        let until = Instant::now() + Duration::from_secs(30);
        while !checkout.join(".git/index.lock").exists() {
            assert!(Instant::now() < until, "git never took the lock");
            std::thread::sleep(Duration::from_millis(5));
        }
        child
    }
    #[cfg(unix)]
    #[test]
    fn retry_clears_a_dead_gits_lock_and_never_a_live_ones() {
        let (_root, checkout, data) = repository();
        let _lock = crate::DataLock::acquire(&data, None).unwrap();
        let plan = CheckoutPlan {
            fetch_remote: false,
            branch: "cloud/feature".into(),
            base_ref: "main".into(),
            cache_path: None,
            source_commit: None,
            repository_url: None,
        };
        let holder = std::cell::RefCell::new(hold_index_lock(&checkout));
        let attempt = || {
            prepare_with(
                &data,
                &checkout,
                "workspace",
                "storage",
                &plan,
                &|_, _| bail!("nothing to fetch"),
                &|_| Ok(()),
                &|| holder.borrow_mut().try_wait().unwrap().is_none(),
            )
        };
        let index_lock = checkout.join(".git/index.lock");
        // The first attempt meets the lock; so does a retry while its owner
        // lives, and the owner keeps it.
        for _ in 0..2 {
            let error = attempt().unwrap_err();
            assert!(
                git_output::failure_stderr(&error).is_some_and(|e| e.contains("index.lock")),
                "{error:#}"
            );
            assert!(index_lock.exists());
        }
        let group = holder.borrow().id() as i32;
        assert_eq!(unsafe { libc::kill(-group, libc::SIGKILL) }, 0);
        holder.borrow_mut().wait().unwrap();
        assert!(index_lock.exists(), "a killed git leaves its lock");
        // What a switch cut off a moment later leaves as well.
        std::fs::create_dir_all(checkout.join(".git/refs/heads/cloud")).unwrap();
        std::fs::write(checkout.join(".git/HEAD.lock"), "").unwrap();
        std::fs::write(checkout.join(".git/refs/heads/cloud/feature.lock"), "").unwrap();
        attempt().unwrap();
        assert_eq!(
            git(&checkout, &["branch", "--show-current"]).unwrap(),
            "cloud/feature"
        );
        assert!(!index_lock.exists());
    }
    #[test]
    fn a_prepared_checkout_is_recognized_only_for_its_own_plan() {
        let (_root, checkout, data) = repository();
        let _lock = crate::DataLock::acquire(&data, None).unwrap();
        let plan = CheckoutPlan {
            fetch_remote: false,
            branch: "cloud/feature".into(),
            base_ref: "main".into(),
            cache_path: None,
            source_commit: None,
            repository_url: None,
        };
        assert!(!already_prepared(
            &data,
            &checkout,
            "workspace",
            "storage",
            &plan
        ));
        prepare(&data, &checkout, "workspace", "storage", &plan).unwrap();
        assert!(already_prepared(
            &data,
            &checkout,
            "workspace",
            "storage",
            &plan
        ));
        assert!(!already_prepared(
            &data, &checkout, "other", "storage", &plan
        ));
        assert!(!already_prepared(
            &data,
            &checkout,
            "workspace",
            "other",
            &plan
        ));
        let other = CheckoutPlan {
            branch: "cloud/other".into(),
            ..plan.clone()
        };
        assert!(!already_prepared(
            &data,
            &checkout,
            "workspace",
            "storage",
            &other
        ));
    }
    #[test]
    fn conflicting_branch_is_not_reset() {
        let (_root, checkout, data) = repository();
        let _lock = crate::DataLock::acquire(&data, None).unwrap();
        git(&checkout, &["switch", "-c", "occupied"]).unwrap();
        std::fs::write(checkout.join("tracked"), "newer").unwrap();
        git(&checkout, &["commit", "-am", "Newer"]).unwrap();
        let head = git(&checkout, &["rev-parse", "HEAD"]).unwrap();
        git(&checkout, &["switch", "main"]).unwrap();
        let plan = CheckoutPlan {
            fetch_remote: false,
            branch: "occupied".into(),
            base_ref: "main".into(),
            cache_path: None,
            source_commit: None,
            repository_url: None,
        };
        assert!(prepare(&data, &checkout, "workspace", "storage", &plan).is_err());
        assert_eq!(git(&checkout, &["rev-parse", "occupied"]).unwrap(), head);
        assert_eq!(
            git(&checkout, &["branch", "--show-current"]).unwrap(),
            "main"
        );
    }

    #[test]
    fn interrupted_staged_install_resumes_moves_without_replacing_the_open_directory() {
        let (root, source, data) = repository();
        std::fs::create_dir_all(&data).unwrap();
        let stage = root.path().join(".rust-checkout-interrupted");
        assert!(
            Command::new("git")
                .args(["clone", "--no-hardlinks"])
                .arg(&source)
                .arg(&stage)
                .output()
                .unwrap()
                .status
                .success()
        );
        let destination = root.path().join("early-agent-cwd");
        std::fs::create_dir(&destination).unwrap();
        let open_directory = std::fs::File::open(&destination).unwrap();
        let entries: Vec<_> = std::fs::read_dir(&stage)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        let plan = CheckoutPlan {
            fetch_remote: true,
            branch: "task/early".into(),
            base_ref: "main".into(),
            cache_path: None,
            source_commit: None,
            repository_url: None,
        };
        let install = CacheInstall {
            version: 1,
            workspace: "workspace".into(),
            incarnation: "disk".into(),
            destination: destination.to_string_lossy().into(),
            stage: stage.to_string_lossy().into(),
            plan: plan.clone(),
            entries: entries.clone(),
        };
        atomic_write(
            &data.join("rust-repository-cache-install.json"),
            &serde_json::to_vec(&install).unwrap(),
        )
        .unwrap();
        // Simulate loss of the process after its first journaled move.
        std::fs::rename(stage.join(&entries[0]), destination.join(&entries[0])).unwrap();
        install_cached_checkout(&data, &destination, "workspace", "disk", &plan, &|_, _| {
            panic!("a retained install must not fetch again")
        })
        .unwrap();
        assert!(!stage.exists());
        assert!(destination.join("tracked").is_file());
        assert!(destination.join(".git").is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            assert_eq!(
                open_directory.metadata().unwrap().ino(),
                std::fs::metadata(&destination).unwrap().ino()
            );
        }
    }

    #[test]
    fn public_fetch_rejects_credential_and_foreign_repository_urls() {
        assert!(valid_repository_url("https://github.com/example/app.git"));
        for url in [
            "http://github.com/example/app.git",
            "https://github.com.attacker.test/example/app.git",
            "https://user:secret@github.com/example/app.git",
            "https://github.com/example/app.git?token=secret",
            "https://github.com/example/app.git#secret",
            "file:///private/repository",
        ] {
            assert!(!valid_repository_url(url));
        }
    }
}

#[derive(Serialize, Deserialize)]
struct CacheInstall {
    version: u8,
    workspace: String,
    incarnation: String,
    destination: String,
    stage: String,
    plan: CheckoutPlan,
    #[serde(default)]
    entries: Vec<std::ffi::OsString>,
}
fn install_cached_checkout(
    directory: &Path,
    destination: &Path,
    workspace: &str,
    incarnation: &str,
    plan: &CheckoutPlan,
    fetch: &dyn Fn(&Path, &CheckoutPlan) -> Result<String>,
) -> Result<()> {
    let cache = plan.cache_path.as_deref();
    ensure!(
        destination.is_absolute(),
        "runtime_repository_destination_invalid"
    );
    let expected = if let Some(cache) = cache {
        ensure!(
            cache.is_absolute() && !std::fs::symlink_metadata(cache)?.file_type().is_symlink(),
            "runtime_repository_cache_invalid"
        );
        let expected = plan
            .source_commit
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("runtime_repository_cache_commit_missing"))?;
        ensure!(
            (expected.len() == 40 || expected.len() == 64)
                && expected.bytes().all(|b| b.is_ascii_hexdigit()),
            "runtime_repository_cache_commit_invalid"
        );
        Some(expected)
    } else {
        ensure!(plan.fetch_remote, "runtime_repository_cache_missing");
        None
    };
    let parent = destination
        .parent()
        .ok_or_else(|| anyhow::anyhow!("runtime_repository_destination_invalid"))?;
    std::fs::create_dir_all(parent)?;
    std::fs::create_dir_all(directory)?;
    let receipt = directory.join("rust-repository-cache-install.json");
    let mut install = if receipt.exists() {
        let prior: CacheInstall = serde_json::from_slice(&std::fs::read(&receipt)?)?;
        ensure!(
            prior.version == 1
                && prior.workspace == workspace
                && prior.incarnation == incarnation
                && prior.destination == destination.to_string_lossy()
                && prior.plan == *plan,
            "runtime_repository_cache_identity_mismatch"
        );
        prior
    } else {
        if std::fs::symlink_metadata(destination).is_ok() {
            ensure!(
                !std::fs::symlink_metadata(destination)?
                    .file_type()
                    .is_symlink()
                    && std::fs::read_dir(destination)?.next().is_none(),
                "runtime_repository_destination_occupied"
            );
        }
        let stage = parent.join(format!(".rust-checkout-{}", uuid::Uuid::new_v4().simple()));
        let mut cleanup = StagingCheckout {
            path: stage.clone(),
            preserve: false,
        };
        if let Some(cache) = cache {
            ensure!(
                git(cache, &["rev-parse", "--is-bare-repository"])? == "true",
                "runtime_repository_cache_not_bare"
            );
            git(
                cache,
                &[
                    "cat-file",
                    "-e",
                    &format!("{}^{{commit}}", expected.expect("cache requires commit")),
                ],
            )?;
            let cloned = Command::new("git")
                .args([
                    "-c",
                    "core.hooksPath=/dev/null",
                    "clone",
                    "--quiet",
                    "--no-checkout",
                    "--no-hardlinks",
                    "--",
                ])
                .arg(cache)
                .arg(&stage)
                .stdin(Stdio::null())
                .output()?;
            ensure!(
                cloned.status.success(),
                "runtime_repository_cache_clone_failed"
            );
        } else {
            std::fs::create_dir(&stage)?;
            git(
                &stage,
                &["init", "--quiet", "--initial-branch=zuse-preparing"],
            )?;
            git(
                &stage,
                &[
                    "remote",
                    "add",
                    "origin",
                    "https://github.com/placeholder/placeholder.git",
                ],
            )?;
        }
        let url = plan
            .repository_url
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("runtime_repository_url_missing"))?;
        ensure!(valid_repository_url(url), "runtime_repository_url_invalid");
        git(&stage, &["remote", "set-url", "origin", url])?;
        let selected_ref = if plan.fetch_remote {
            "FETCH_HEAD".to_owned()
        } else if git(
            &stage,
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{}^{{commit}}", plan.base_ref),
            ],
        )
        .is_ok()
        {
            plan.base_ref.clone()
        } else {
            format!("refs/remotes/origin/{}", plan.base_ref)
        };
        let commit = if plan.fetch_remote {
            fetch(&stage, plan)?
        } else {
            git(
                &stage,
                &[
                    "rev-parse",
                    "--verify",
                    "--end-of-options",
                    &format!("{selected_ref}^{{commit}}"),
                ],
            )?
        };
        ensure!(
            matches!(commit.len(), 40 | 64) && commit.bytes().all(|b| b.is_ascii_hexdigit()),
            "runtime_repository_remote_commit_invalid"
        );
        // This is a new private staging checkout; no user tree is reset or replaced.
        git(
            &stage,
            &[
                "-c",
                "core.hooksPath=/dev/null",
                "checkout",
                "--quiet",
                "--detach",
                &commit,
            ],
        )?;
        if plan.fetch_remote && plan.base_ref.starts_with("refs/") {
            git(&stage, &["update-ref", &plan.base_ref, "FETCH_HEAD"])?;
        } else if selected_ref != plan.base_ref
            && plan.base_ref != "HEAD"
            && !plan.base_ref.starts_with("refs/")
            && !(matches!(plan.base_ref.len(), 40 | 64)
                && plan.base_ref.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            git(
                &stage,
                &[
                    "update-ref",
                    &format!("refs/heads/{}", plan.base_ref),
                    &commit,
                ],
            )?;
            if plan.fetch_remote {
                git(
                    &stage,
                    &[
                        "update-ref",
                        &format!("refs/remotes/origin/{}", plan.base_ref),
                        &commit,
                    ],
                )?;
            }
        }
        // The branch resolver uses the fetched commit even for a full ref or SHA.
        if plan.fetch_remote {
            git(
                &stage,
                &["update-ref", "refs/zuse/requested-source", &commit],
            )?;
        }
        let install = CacheInstall {
            version: 1,
            workspace: workspace.into(),
            incarnation: incarnation.into(),
            destination: destination.to_string_lossy().into(),
            stage: stage.to_string_lossy().into(),
            plan: plan.clone(),
            entries: vec![],
        };
        atomic_write(&receipt, &serde_json::to_vec(&install)?)?;
        cleanup.preserve = true;
        install
    };
    let stage = std::path::PathBuf::from(&install.stage);
    ensure!(
        stage.parent() == Some(parent)
            && stage
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(".rust-checkout-")),
        "runtime_repository_cache_stage_invalid"
    );
    if stage.exists() {
        // Preserve the inode held by a concurrently started harness/PTY. The
        // complete staged tree is installed under a durable list of entries;
        // interruption resumes moves, never overwrites an existing entry.
        if install.entries.is_empty() {
            ensure!(
                !destination.exists() || std::fs::read_dir(destination)?.next().is_none(),
                "runtime_repository_destination_occupied"
            );
            install.entries = std::fs::read_dir(&stage)?
                .map(|entry| entry.map(|entry| entry.file_name()))
                .collect::<std::io::Result<_>>()?;
            atomic_write(&receipt, &serde_json::to_vec(&install)?)?;
        }
        std::fs::create_dir_all(destination)?;
        ensure!(
            !std::fs::symlink_metadata(destination)?
                .file_type()
                .is_symlink(),
            "runtime_repository_destination_invalid"
        );
        for entry in std::fs::read_dir(destination)? {
            ensure!(
                install.entries.contains(&entry?.file_name()),
                "runtime_repository_destination_occupied"
            );
        }
        for entry in &install.entries {
            let path = std::path::Path::new(entry);
            ensure!(
                path.components().count() == 1
                    && matches!(
                        path.components().next(),
                        Some(std::path::Component::Normal(_))
                    ),
                "runtime_repository_cache_identity_mismatch"
            );
            let from = stage.join(entry);
            let to = destination.join(entry);
            match (
                std::fs::symlink_metadata(&from),
                std::fs::symlink_metadata(&to),
            ) {
                (Ok(_), Err(error)) if error.kind() == std::io::ErrorKind::NotFound => {
                    std::fs::rename(from, to)?
                }
                (Err(error), Ok(_)) if error.kind() == std::io::ErrorKind::NotFound => {}
                _ => bail!("runtime_repository_install_conflict"),
            }
        }
        std::fs::File::open(destination)?.sync_all()?;
        std::fs::File::open(&stage)?.sync_all()?;
        std::fs::remove_dir(&stage)?;
        std::fs::File::open(parent)?.sync_all()?;
    }
    ensure!(
        destination.is_dir()
            && !std::fs::symlink_metadata(destination)?
                .file_type()
                .is_symlink(),
        "runtime_repository_cache_install_missing"
    );
    if let Some(expected) = expected {
        git(
            destination,
            &["cat-file", "-e", &format!("{expected}^{{commit}}")],
        )?;
    }
    Ok(())
}

struct StagingCheckout {
    path: std::path::PathBuf,
    preserve: bool,
}
impl Drop for StagingCheckout {
    fn drop(&mut self) {
        if !self.preserve {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}
fn valid_repository_url(value: &str) -> bool {
    reqwest::Url::parse(value).ok().is_some_and(|url| {
        url.scheme() == "https"
            && url.host_str() == Some("github.com")
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.port().is_none()
            && !url.path().contains(['\n', '\r', '\0'])
            && url.path().trim_matches('/').split('/').count() == 2
    })
}
fn fetch_remote(checkout: &Path, plan: &CheckoutPlan) -> Result<String> {
    fetch_remote_with_helper(checkout, plan, None)
}
fn fetch_remote_with_helper(
    checkout: &Path,
    plan: &CheckoutPlan,
    helper: Option<&str>,
) -> Result<String> {
    fetch_remote_with_helper_cancellable(checkout, plan, helper, None)
}
fn fetch_remote_with_helper_cancellable(
    checkout: &Path,
    plan: &CheckoutPlan,
    helper: Option<&str>,
    cancel: Option<&tokio_util::sync::CancellationToken>,
) -> Result<String> {
    ensure!(
        !cancel.is_some_and(|cancel| cancel.is_cancelled()),
        "runtime_repository_fetch_cancelled"
    );
    let url = plan
        .repository_url
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("runtime_repository_url_missing"))?;
    ensure!(
        valid_repository_url(url)
            && !plan.base_ref.starts_with('-')
            && !plan.base_ref.contains('\0'),
        "runtime_repository_ref_invalid"
    );
    let mut command = signed_in_git(helper)?;
    if let Some(helper) = helper {
        git(
            checkout,
            &[
                "config",
                "--local",
                "--replace-all",
                "credential.helper",
                "",
            ],
        )?;
        git(
            checkout,
            &["config", "--local", "--add", "credential.helper", helper],
        )?;
        git(
            checkout,
            &["config", "--local", "credential.useHttpPath", "true"],
        )?;
    }
    command.arg("-C").arg(checkout).args([
        "fetch",
        "--quiet",
        "--no-tags",
        "--depth=1",
        "--filter=blob:none",
        "--",
        "origin",
        &plan.base_ref,
    ]);
    run_fetch(command, &[], cancel, Duration::from_secs(120))?;
    git(checkout, &["rev-parse", "--verify", "FETCH_HEAD^{commit}"])
}
/// Git that signs in to GitHub with this computer's helper only, and never
/// asks, follows a redirect or runs a hook.
fn signed_in_git(helper: Option<&str>) -> Result<Command> {
    let mut command = Command::new("git");
    command.args([
        "-c",
        "credential.helper=",
        "-c",
        "http.extraHeader=",
        "-c",
        "http.followRedirects=false",
        "-c",
        "core.hooksPath=/dev/null",
    ]);
    if let Some(helper) = helper {
        ensure!(
            helper.len() <= 4096 && !helper.contains(['\n', '\r', '\0']),
            "runtime_git_helper_invalid"
        );
        command.args([
            "-c",
            &format!("credential.helper={helper}"),
            "-c",
            "credential.useHttpPath=true",
        ]);
    }
    command
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "/bin/false")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_CONFIG_COUNT", "0");
    Ok(command)
}
fn run_fetch(
    mut command: Command,
    input: &[u8],
    cancel: Option<&tokio_util::sync::CancellationToken>,
    limit: Duration,
) -> Result<()> {
    command
        .stdin(if input.is_empty() {
            Stdio::null()
        } else {
            Stdio::piped()
        })
        .stdout(Stdio::null())
        // Kept (bounded, scrubbed) so a failed fetch says why.
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command.spawn()?;
    if let Some(mut pipe) = child.stdin.take() {
        let input = input.to_vec();
        // Its own thread: Git may stop reading. Its exit says how it went.
        std::thread::spawn(move || std::io::Write::write_all(&mut pipe, &input));
    }
    tracing::info!(
        pid = child.id(),
        started_at_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64,
        "Cloud Git fetch process started"
    );
    wait_for_fetch(child, cancel, limit)
}

/// Drains a child's stderr on its own thread (so git never blocks on a full
/// pipe), keeping at most `MAX_CAPTURE_BYTES`: the newest bytes win.
fn capture_stderr(
    stderr: Option<std::process::ChildStderr>,
) -> Option<std::thread::JoinHandle<Vec<u8>>> {
    let mut stderr = stderr?;
    Some(std::thread::spawn(move || {
        use std::io::Read;
        let mut kept = Vec::new();
        let mut block = [0u8; 8192];
        while let Ok(read) = stderr.read(&mut block) {
            if read == 0 {
                break;
            }
            kept.extend_from_slice(&block[..read]);
            if kept.len() > git_output::MAX_CAPTURE_BYTES {
                kept.drain(..kept.len() - git_output::MAX_CAPTURE_BYTES);
            }
        }
        kept
    }))
}

fn wait_for_fetch(
    mut child: std::process::Child,
    cancel: Option<&tokio_util::sync::CancellationToken>,
    timeout: std::time::Duration,
) -> Result<()> {
    let pid = child.id();
    let stderr = capture_stderr(child.stderr.take());
    let failure = |code: &'static str, stderr: Option<std::thread::JoinHandle<Vec<u8>>>| {
        let output = stderr
            .and_then(|reader| reader.join().ok())
            .unwrap_or_default();
        let failure = GitFailure::new(code, &output, &[]);
        tracing::warn!(code, stderr = %failure.stderr, "Cloud Git fetch failed");
        anyhow::Error::new(failure)
    };
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait()? {
            if !status.success() {
                return Err(failure("runtime_repository_fetch_failed", stderr));
            }
            break;
        }
        let cancelled = cancel.is_some_and(|cancel| cancel.is_cancelled());
        if cancelled || std::time::Instant::now() >= deadline {
            #[cfg(unix)]
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
            let _ = child.kill();
            let _ = child.wait();
            return Err(failure(
                if cancelled {
                    "runtime_repository_fetch_cancelled"
                } else {
                    "runtime_repository_fetch_timeout"
                },
                stderr,
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    Ok(())
}
