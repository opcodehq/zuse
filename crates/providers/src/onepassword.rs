//! Reads 1Password references with 1Password's own command-line tool, `op`,
//! on the computer that runs the agent.
//!
//! ```text
//! settings, env, headers ──▶ "op://vault/item/field"   saved, shown
//!                                   │ resolve, when a process or request needs it
//!                                   ▼
//!                               op read ──▶ value      memory only, HOLD at most
//! ```
//!
//! A value never reaches a file, a log or a reply, and [`handed_over`] hides it
//! when an agent prints it. Failures are reported as a [`SecretProblem`]; `op`'s
//! own output is read to tell them apart and dropped.
use crate::{
    credentials::redaction::{Secrets, handed_over},
    process::{Command, Stdio, owned},
};
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock, PoisonError},
    time::{Duration, Instant},
};
use tokio::io::AsyncReadExt;
use zeroize::Zeroizing;
use zuse_protocol::secret_reference::{self, SecretProblem, SecretReference};

/// Long enough to approve the request in the 1Password app.
const READ_TIMEOUT: Duration = Duration::from_secs(30);
/// Every model request needs its key, and each read may ask for approval. A
/// key changed in 1Password is picked up within this time, or by a check.
const HOLD: Duration = Duration::from_secs(10 * 60);
const MAX_VALUE: usize = 64 * 1024;

pub type Secret = Zeroizing<String>;

/// `value` itself, or what 1Password holds when `value` is a reference.
pub async fn resolve(value: &str) -> Result<Secret, SecretProblem> {
    match secret_reference::parse(value) {
        Some(reference) => reader().read(reference?, false).await,
        None => Ok(Zeroizing::new(value.to_owned())),
    }
}

/// A key for an HTTP header: [`resolve`] without the line break a pasted
/// 1Password field can end in.
pub async fn resolve_key(value: &str) -> Result<Secret, SecretProblem> {
    let secret = resolve(value).await?;
    Ok(Zeroizing::new(secret.trim().to_owned()))
}

/// [`resolve`] for each variable or header, where a reference may follow a
/// scheme as in `Bearer op://…`. The error names the entry that failed.
pub async fn resolve_all(
    values: BTreeMap<String, String>,
) -> Result<BTreeMap<String, Secret>, (String, SecretProblem)> {
    let mut resolved = BTreeMap::new();
    for (name, value) in values {
        let (scheme, value) = secret_reference::split_scheme(&value);
        let secret = match resolve(value).await {
            Ok(secret) => Zeroizing::new(format!("{scheme}{}", secret.as_str())),
            Err(problem) => return Err((name, problem)),
        };
        resolved.insert(name, secret);
    }
    Ok(resolved)
}

/// Ask 1Password now, whatever is held in memory.
pub async fn check(reference: &str) -> Result<(), SecretProblem> {
    let reference = secret_reference::parse(reference).ok_or(SecretProblem::Malformed)??;
    reader().read(reference, true).await.map(drop)
}

/// Whether `value` can be used without asking 1Password, for work nobody
/// asked for: it must not make an approval prompt appear.
pub fn at_hand(value: &str) -> bool {
    match secret_reference::parse(value) {
        Some(Ok(reference)) => reader().held(&reference).is_some(),
        Some(Err(_)) => false,
        None => true,
    }
}

fn reader() -> &'static Reader {
    static READER: OnceLock<Reader> = OnceLock::new();
    READER.get_or_init(|| Reader {
        seen: handed_over(),
        ..Reader::new(find_tool, READ_TIMEOUT)
    })
}

fn find_tool() -> Option<PathBuf> {
    crate::executable::find_on_paths_matching_with(
        "op",
        vec![
            "/opt/homebrew/bin/op".into(),
            "/usr/local/bin/op".into(),
            "/usr/bin/op".into(),
        ],
        &|key| std::env::var_os(key),
        crate::shell_env::login_shell_path(),
        crate::executable::Platform::current(),
        |_| true,
    )
}

struct Held {
    value: Secret,
    until: Instant,
}

#[derive(Clone)]
struct Reader {
    find: Arc<dyn Fn() -> Option<PathBuf> + Send + Sync>,
    timeout: Duration,
    held: Arc<Mutex<HashMap<SecretReference, Held>>>,
    seen: Arc<Secrets>,
    /// One `op` at a time: the first may be waiting for an unlock that lets
    /// the others through.
    turn: Arc<tokio::sync::Mutex<()>>,
}

impl Reader {
    fn new(find: impl Fn() -> Option<PathBuf> + Send + Sync + 'static, timeout: Duration) -> Self {
        Self {
            find: Arc::new(find),
            timeout,
            held: Arc::default(),
            seen: Arc::default(),
            turn: Arc::default(),
        }
    }

    fn held(&self, reference: &SecretReference) -> Option<Secret> {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        held.retain(|_, entry| entry.until > now);
        held.get(reference).map(|entry| entry.value.clone())
    }

    async fn read(&self, reference: SecretReference, fresh: bool) -> Result<Secret, SecretProblem> {
        if !fresh && let Some(value) = self.held(&reference) {
            return Ok(value);
        }
        // On its own task: a caller that gives up must not cancel an approval
        // someone is about to give.
        let reader = self.clone();
        tokio::spawn(async move {
            let _turn = reader.turn.lock().await;
            if !fresh && let Some(value) = reader.held(&reference) {
                return Ok(value);
            }
            let result = tokio::time::timeout(reader.timeout, reader.run(&reference))
                .await
                .unwrap_or(Err(SecretProblem::TimedOut));
            if let Ok(value) = &result {
                let hidden = reader.seen.record(value.trim());
                hidden.map_err(|_| SecretProblem::Failed)?;
                let entry = Held {
                    value: value.clone(),
                    until: Instant::now() + HOLD,
                };
                reader
                    .held
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(reference, entry);
            }
            result
        })
        .await
        .unwrap_or(Err(SecretProblem::Failed))
    }

    async fn run(&self, reference: &SecretReference) -> Result<Secret, SecretProblem> {
        let find = self.find.clone();
        // The first lookup may start the login shell to learn its PATH.
        let tool = tokio::task::spawn_blocking(move || find())
            .await
            .ok()
            .flatten()
            .ok_or(SecretProblem::NotInstalled)?;
        let mut command = Command::new(&tool);
        // The tool's cache runs a daemon that can't show a prompt.
        command.args(["read", "--cache=false", "--no-newline"]);
        if let Some(account) = reference.account() {
            command.arg(format!("--account={account}"));
        }
        command.arg(reference.path());
        owned::configure(&mut command);
        crate::compose_child_path(&mut command, &tool);
        command
            .env_remove("OP_FORMAT")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = owned::Child::new(command.spawn().map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => SecretProblem::NotInstalled,
            _ => SecretProblem::Failed,
        })?);
        let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
            return Err(SecretProblem::Failed);
        };
        // Sized up front, so growing never leaves a copy behind.
        let mut value = Zeroizing::new(Vec::with_capacity(MAX_VALUE + 1));
        let mut error = Vec::new();
        let (mut stdout, mut stderr) = (stdout.take(MAX_VALUE as u64 + 1), stderr.take(16 * 1024));
        let (read, _) = tokio::join!(
            stdout.read_to_end(&mut value),
            stderr.read_to_end(&mut error),
        );
        let status = child.wait().await.map_err(|_| SecretProblem::Failed)?;
        if !status.success() {
            let problem = problem_in(&String::from_utf8_lossy(&error));
            tracing::warn!(?problem, "1Password reference not read");
            return Err(problem);
        }
        if read.is_err() || value.len() > MAX_VALUE {
            return Err(SecretProblem::Failed);
        }
        let value = std::str::from_utf8(&value).map_err(|_| SecretProblem::Failed)?;
        if value.trim().is_empty() {
            return Err(SecretProblem::Empty);
        }
        Ok(Zeroizing::new(value.to_owned()))
    }
}

/// `op` has one exit code for everything, so its message tells what happened.
/// Order matters: a sign-in failure can also mention an account or a 403.
fn problem_in(message: &str) -> SecretProblem {
    let message = message.to_lowercase();
    let says = |phrases: &[&str]| phrases.iter().any(|phrase| message.contains(phrase));
    if says(&["multiple accounts", "more than one account"]) {
        SecretProblem::SeveralAccounts
    } else if says(&[
        "authorization prompt dismissed",
        "authorization timeout",
        "authorization denied",
        "connecting to desktop app",
        "connect to 1password app",
        "is locked",
    ]) {
        SecretProblem::Locked
    } else if says(&[
        "not currently signed in",
        "not signed in",
        "no accounts configured",
        "session expired",
        "found no accounts",
        "signin credentials",
        "service account session",
        "service account token",
        "(401)",
    ]) {
        SecretProblem::SignedOut
    } else if says(&[
        "(403)",
        "forbidden",
        "not authorized",
        "aren't authorized",
        "permission",
    ]) {
        SecretProblem::NoAccess
    } else if says(&[
        "isn't an item",
        "isn't a vault",
        "isn't a field",
        "does not have a field",
        "doesn't have a field",
        "could not find",
        "couldn't find",
        "not found",
        "no item",
        "deleted or archived",
    ]) {
        SecretProblem::NotFound
    } else if says(&["invalid secret reference"]) {
        SecretProblem::Malformed
    } else {
        SecretProblem::Failed
    }
}

#[cfg(all(test, unix))]
#[path = "onepassword_tests.rs"]
mod tests;
