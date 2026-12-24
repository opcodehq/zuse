//! Login-shell PATH snapshot.
//!
//! GUI/service launches (Dock, Finder, launchd, systemd) never run the user's
//! shell init, so the daemon's own PATH misses everything the shell shapes:
//! nvm's shell function, fnm multishells, asdf/mise shims, custom npm
//! prefixes, nix profiles, `~/.zshrc` exports. The hardcoded known-location
//! lists in the resolvers cover the common managers, but the only fix that
//! works for *any* setup is asking the user's actual shell: spawn it once as
//! an interactive login shell, have it print its environment between markers,
//! and keep the PATH it reports. If `codex`/`claude` runs in their terminal,
//! it resolves here too.
//!
//! The snapshot is captured once per process (cached, including a negative
//! result) and is defensive about hostile shell init:
//! - `-lic` first (interactive login — nvm and friends load in rc files),
//!   falling back to `-lc` if that produces nothing (some rc files hang or
//!   `exec` a multiplexer when interactive).
//! - Output is read on a side thread into a shared buffer; the poll loop
//!   returns as soon as the end marker appears, so init that blocks *after*
//!   printing (or grandchildren inheriting the pipe) can't wedge us.
//! - A hard per-attempt timeout kills the shell.
//!
//! Set `ZUSE_NO_LOGIN_SHELL=1` to disable the snapshot entirely.

use std::ffi::OsString;
use std::sync::RwLock;

static CACHE: RwLock<Option<Option<OsString>>> = RwLock::new(None);

/// The PATH the user's login shell reports, captured once and cached until
/// [`refresh`] is called (for example after an in-app agent installation).
/// `None` when disabled, non-unix, no usable shell, or the shell never
/// produced a parseable snapshot.
pub fn login_shell_path() -> Option<OsString> {
    #[cfg(unix)]
    {
        if let Some(cached) = CACHE
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            return cached.clone();
        }
        let captured = unix::capture();
        let mut guard = CACHE
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.get_or_insert(captured).clone()
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// Re-capture the login-shell PATH snapshot, replacing any cached value.
/// Used after an explicit in-app installer finishes so newly added profile
/// PATH entries take effect without restarting the app.
pub(crate) fn refresh() -> Option<OsString> {
    #[cfg(unix)]
    {
        let captured = unix::capture();
        let mut guard = CACHE
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = Some(captured.clone());
        captured
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// Holds the Windows directories [`set_windows_dirs_aside`] took off `PATH`.
#[cfg(target_os = "linux")]
const WINDOWS_PATH: &str = "ZUSE_WSL_WINDOWS_PATH";

/// WSL puts the Windows `PATH` after its own. Looking there finds the
/// Windows `claude`, `node` or `npm`, which run outside Linux and can't work
/// on its files. Take those directories off this process's `PATH`;
/// terminals and agents get them back at the end, so `explorer.exe` or
/// `code` keep working there.
///
/// # Safety
/// Nothing else may read or write the environment meanwhile: call it before
/// starting threads that do.
#[cfg(target_os = "linux")]
pub unsafe fn set_windows_dirs_aside() {
    let Some(path) = std::env::var_os("PATH") else {
        return;
    };
    let (windows, linux): (Vec<_>, Vec<_>) =
        std::env::split_paths(&path).partition(|dir| on_windows_drive(dir));
    if windows.is_empty() {
        return;
    }
    if let (Ok(linux), Ok(windows)) = (std::env::join_paths(linux), std::env::join_paths(windows)) {
        // SAFETY: the caller's.
        unsafe {
            std::env::set_var("PATH", linux);
            std::env::set_var(WINDOWS_PATH, windows);
        }
    }
}

/// `/mnt/c/...`: where WSL mounts a Windows drive.
#[cfg(target_os = "linux")]
fn on_windows_drive(dir: &std::path::Path) -> bool {
    let mut parts = dir
        .strip_prefix("/mnt")
        .into_iter()
        .flat_map(|rest| rest.iter());
    parts
        .next()
        .is_some_and(|drive| drive.len() == 1 && drive.as_encoded_bytes()[0].is_ascii_alphabetic())
}

/// The directories to put last on a child's `PATH`: Windows's, under WSL.
pub fn windows_dirs() -> Vec<std::path::PathBuf> {
    #[cfg(target_os = "linux")]
    if let Some(path) = std::env::var_os(WINDOWS_PATH) {
        return std::env::split_paths(&path).collect();
    }
    Vec::new()
}

/// Kick off the snapshot on a background thread so the first harness resolve
/// doesn't pay the shell-startup latency inline. Call at daemon startup.
pub fn prewarm() {
    #[cfg(unix)]
    {
        let _ = std::thread::Builder::new()
            .name("zuse-shell-env".into())
            .spawn(|| {
                let _ = login_shell_path();
            });
    }
}

#[cfg(unix)]
mod unix {
    use std::ffi::OsString;
    use std::io::Read;
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};
    use std::process::Stdio;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    const BEGIN_MARKER: &str = "__ZUSE_SHELL_ENV_BEGIN__";
    const END_MARKER: &str = "__ZUSE_SHELL_ENV_END__";
    /// Enough for any sane environment; a runaway rc file can't OOM us.
    const MAX_OUTPUT: usize = 2 * 1024 * 1024;
    const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(5);
    /// After the shell exits, wait this long for the pipe to flush.
    const EXIT_FLUSH_GRACE: Duration = Duration::from_millis(250);

    pub(super) fn capture() -> Option<OsString> {
        if std::env::var_os("ZUSE_NO_LOGIN_SHELL").is_some_and(|v| !v.is_empty()) {
            return None;
        }
        let shell = user_shell()?;
        snapshot_path(&shell, ATTEMPT_TIMEOUT)
    }

    /// The user's shell: `$SHELL`, then the passwd entry, then well-known
    /// defaults. Non-executables and nologin shells are skipped.
    fn user_shell() -> Option<PathBuf> {
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Some(s) = std::env::var_os("SHELL").filter(|s| !s.is_empty()) {
            candidates.push(PathBuf::from(s));
        }
        // systemd/launchd services often start without SHELL — passwd has it.
        if let Some(p) = passwd_shell() {
            candidates.push(p);
        }
        candidates.push(PathBuf::from("/bin/zsh"));
        candidates.push(PathBuf::from("/bin/bash"));
        candidates.push(PathBuf::from("/bin/sh"));
        candidates.into_iter().find(|p| {
            let name = p.file_name().map(|n| n.to_string_lossy().to_string());
            let blocked = matches!(name.as_deref(), Some("nologin" | "false") | None);
            !blocked && is_executable(p)
        })
    }

    fn passwd_shell() -> Option<PathBuf> {
        // SAFETY: getpwuid's static buffer is only read here, and callers are
        // serialized through the OnceLock init above.
        unsafe {
            let pw = libc::getpwuid(libc::getuid());
            if pw.is_null() || (*pw).pw_shell.is_null() {
                return None;
            }
            let shell = std::ffi::CStr::from_ptr((*pw).pw_shell);
            (!shell.to_bytes().is_empty())
                .then(|| PathBuf::from(std::ffi::OsStr::from_bytes(shell.to_bytes())))
        }
    }

    fn is_executable(p: &Path) -> bool {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }

    /// Flag sets to try, most-loaded first. csh/tcsh reject `-l` combined with
    /// `-c`; fish runs config.fish for every invocation, so `-l` alone loads
    /// everything without interactive-mode side effects.
    fn attempt_flag_sets(shell: &Path) -> Vec<Vec<&'static str>> {
        let name = shell
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        match name.as_str() {
            "csh" | "tcsh" => vec![vec!["-c"]],
            "fish" => vec![vec!["-l", "-c"], vec!["-c"]],
            _ => vec![vec!["-l", "-i", "-c"], vec!["-l", "-c"]],
        }
    }

    /// Run `<shell> <flags> 'echo BEGIN; env; echo END'` per flag set until one
    /// yields a parseable PATH.
    pub(super) fn snapshot_path(shell: &Path, timeout: Duration) -> Option<OsString> {
        let script = format!("echo {BEGIN_MARKER}; env; echo {END_MARKER}");
        for flags in attempt_flag_sets(shell) {
            let output = run_and_capture(shell, &flags, &script, timeout);
            if let Some(path) = parse_snapshot_path(&output) {
                return Some(path);
            }
        }
        None
    }

    /// Spawn the shell and collect stdout until the end marker appears, the
    /// child exits (plus a flush grace), or the timeout kills it. The reader
    /// lives on its own thread appending into a shared buffer, so a shell that
    /// blocks after printing — or a grandchild that inherits the pipe and
    /// never closes it — can't hang us on EOF.
    fn run_and_capture(shell: &Path, flags: &[&str], script: &str, timeout: Duration) -> Vec<u8> {
        let mut cmd = std::process::Command::new(shell);
        cmd.args(flags)
            .arg(script)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            // Let rc files detect (and skip work for) this probe, mirroring
            // VSCODE_RESOLVING_ENVIRONMENT; TERM=dumb quiets fancy prompts.
            .env("ZUSE_RESOLVING_ENVIRONMENT", "1")
            .env("TERM", "dumb");
        let Ok(mut child) = cmd.spawn() else {
            return Vec::new();
        };
        let buf = Arc::new(Mutex::new(Vec::<u8>::new()));
        if let Some(mut stdout) = child.stdout.take() {
            let buf = Arc::clone(&buf);
            let _ = std::thread::Builder::new()
                .name("zuse-shell-env-read".into())
                .spawn(move || {
                    let mut chunk = [0u8; 8192];
                    loop {
                        match stdout.read(&mut chunk) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                let mut b = buf
                                    .lock()
                                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                                if b.len() >= MAX_OUTPUT {
                                    break;
                                }
                                b.extend_from_slice(&chunk[..n]);
                            }
                        }
                    }
                });
        }
        let deadline = Instant::now() + timeout;
        let mut exited_at: Option<Instant> = None;
        let mut scanned = 0usize;
        loop {
            {
                let b = buf
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                // Only scan the unscanned tail (minus marker-length overlap).
                let from = scanned.saturating_sub(END_MARKER.len());
                if find_subslice(&b[from..], END_MARKER.as_bytes()).is_some() {
                    break;
                }
                scanned = b.len();
            }
            match exited_at {
                Some(at) if at.elapsed() >= EXIT_FLUSH_GRACE => break,
                Some(_) => {}
                None => match child.try_wait() {
                    Ok(Some(_)) => exited_at = Some(Instant::now()),
                    Ok(None) if Instant::now() >= deadline => {
                        let _ = child.kill();
                        let _ = child.wait();
                        break;
                    }
                    Ok(None) => {}
                    Err(_) => break,
                },
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if exited_at.is_none() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let b = buf
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        b.clone()
    }

    /// Extract PATH from the `env` dump between the LAST begin marker and the
    /// first end marker after it (rc noise printed before our command — or a
    /// marker echoed by init itself — lands before the real one).
    fn parse_snapshot_path(output: &[u8]) -> Option<OsString> {
        let begin = rfind_subslice(output, BEGIN_MARKER.as_bytes())?;
        let after = &output[begin + BEGIN_MARKER.len()..];
        let end = find_subslice(after, END_MARKER.as_bytes())?;
        for line in after[..end].split(|b| *b == b'\n') {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if let Some(value) = line.strip_prefix(b"PATH=")
                && !value.is_empty()
            {
                return Some(OsString::from_vec(value.to_vec()));
            }
        }
        None
    }

    fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack
            .windows(needle.len())
            .position(|window| window == needle)
    }

    fn rfind_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack
            .windows(needle.len())
            .rposition(|window| window == needle)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod wsl_tests {
    use super::on_windows_drive;
    use std::path::Path;

    #[test]
    fn only_drive_mounts_are_windows_directories() {
        for windows in [
            "/mnt/c/Windows/System32",
            "/mnt/d",
            "/mnt/c/Program Files/nodejs",
        ] {
            assert!(on_windows_drive(Path::new(windows)), "{windows}");
        }
        for linux in [
            "/usr/bin",
            "/mnt",
            "/mnt/wsl/bin",
            "/mnt/data/bin",
            "mnt/c",
            "/usr/lib/wsl/lib",
        ] {
            assert!(!on_windows_drive(Path::new(linux)), "{linux}");
        }
    }
}
