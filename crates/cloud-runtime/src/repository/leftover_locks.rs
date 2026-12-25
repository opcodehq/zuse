//! Locks an interrupted preparation left in the checkout.
//!
//! A computer that stops during preparation's own `git switch` keeps git's
//! lock files, and every later attempt then fails on them. Such a lock is
//! removed only when its owner is certainly dead: whoever holds one is a git
//! process that was running before the lock was first seen, so when no git
//! process runs on this computer and the file is still the same one, nobody
//! can own it. Everything that can't be read counts as a running git.
use anyhow::Result;
use std::{path::Path, time::Duration};

/// The engine may run git for a moment at the same time; wait that long for a
/// moment without any.
const QUIET_DEADLINE: Duration = Duration::from_secs(10);

/// Removes the locks preparation's `git switch` takes, if their owner is dead.
/// A lock that can't be proven dead stays, and git reports it as before.
pub(super) fn clear(
    checkout: &Path,
    branch: &str,
    git_running: &dyn Fn() -> bool,
    sleep: &dyn Fn(Duration) -> Result<()>,
) -> Result<()> {
    let git = checkout.join(".git");
    // A linked worktree shares its repository with other checkouts.
    if !std::fs::symlink_metadata(&git).is_ok_and(|m| m.is_dir()) {
        return Ok(());
    }
    let seen: Vec<_> = [
        git.join("index.lock"),
        git.join("HEAD.lock"),
        git.join(format!("refs/heads/{branch}.lock")),
    ]
    .into_iter()
    .filter_map(|path| identity(&path).map(|id| (path, id)))
    .collect();
    if seen.is_empty() {
        return Ok(());
    }
    let step = Duration::from_millis(250);
    let mut waited = Duration::ZERO;
    while git_running() {
        if waited >= QUIET_DEADLINE {
            tracing::warn!("A git lock is in the checkout and git is running; leaving the lock");
            return Ok(());
        }
        sleep(step)?;
        waited += step;
    }
    for (path, id) in seen {
        if identity(&path).as_ref() == Some(&id) {
            std::fs::remove_file(&path)?;
            tracing::warn!(
                lock = %path.strip_prefix(&git).unwrap_or(&path).display(),
                "Removed a git lock an interrupted preparation left behind"
            );
        }
    }
    Ok(())
}

/// Tells one lock file from a later one at the same path.
#[cfg(unix)]
fn identity(path: &Path) -> Option<(u64, u64, i64, i64)> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::symlink_metadata(path).ok()?;
    m.is_file()
        .then(|| (m.dev(), m.ino(), m.ctime(), m.ctime_nsec()))
}
#[cfg(not(unix))]
fn identity(_path: &Path) -> Option<()> {
    None
}

/// Whether any git process runs on this computer, or that can't be told.
pub(super) fn git_running() -> bool {
    git_running_in(Path::new("/proc"))
}

fn git_running_in(proc: &Path) -> bool {
    // Without the first process, other people's processes are hidden too.
    if std::fs::read(proc.join("1/stat")).is_err() {
        return true;
    }
    let Ok(entries) = std::fs::read_dir(proc) else {
        return true;
    };
    for entry in entries {
        let Ok(entry) = entry else { return true };
        let name = entry.file_name();
        if !name
            .to_str()
            .is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
        {
            continue;
        }
        match std::fs::read(entry.path().join("stat")) {
            Ok(stat) if is_live_git(&stat) => return true,
            Ok(_) => {}
            // It ended while we looked.
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    || error.raw_os_error() == Some(libc::ESRCH) => {}
            Err(_) => return true,
        }
    }
    false
}

/// `pid (name) state …`; the name may itself contain parentheses. A zombie
/// has ended and holds nothing.
fn is_live_git(stat: &[u8]) -> bool {
    let stat = String::from_utf8_lossy(stat);
    let (Some(open), Some(close)) = (stat.find('('), stat.rfind(')')) else {
        return true;
    };
    let state = stat[close + 1..].trim_start().chars().next();
    stat[open + 1..close].starts_with("git") && !matches!(state, Some('Z' | 'X'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_computer_without_any_git_counts_as_quiet() {
        let proc = tempfile::tempdir().unwrap();
        let process = |pid: &str, stat: &str| {
            std::fs::create_dir_all(proc.path().join(pid)).unwrap();
            std::fs::write(proc.path().join(pid).join("stat"), stat).unwrap();
        };
        assert!(
            git_running_in(proc.path()),
            "processes that can't be seen count as git"
        );
        process("1", "1 (init) S 0 1");
        process("7", "7 (sh (git) x) S 1 7");
        process("8", "8 (git) Z 1 8");
        std::fs::create_dir(proc.path().join("sys")).unwrap();
        assert!(!git_running_in(proc.path()));
        process("9", "9 (git) S 1 9");
        assert!(git_running_in(proc.path()));
        process("9", "9 (git-remote-http) D 1 9");
        assert!(git_running_in(proc.path()));
        process("9", "unreadable");
        assert!(git_running_in(proc.path()));
    }

    #[test]
    fn a_lock_another_git_took_meanwhile_stays() {
        let root = tempfile::tempdir().unwrap();
        let lock = root.path().join(".git/index.lock");
        std::fs::create_dir(root.path().join(".git")).unwrap();
        std::fs::write(&lock, "first").unwrap();
        // The owner ends, and a new git takes the lock right after the look.
        let look = || {
            std::fs::remove_file(&lock).unwrap();
            std::thread::sleep(Duration::from_millis(20));
            std::fs::write(&lock, "second").unwrap();
            false
        };
        clear(root.path(), "main", &look, &|_| Ok(())).unwrap();
        assert_eq!(std::fs::read_to_string(&lock).unwrap(), "second");
    }
}
