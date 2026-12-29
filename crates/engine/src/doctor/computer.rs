//! What Zuse needs from the computer: a folder, disk space, Git and, on
//! Windows, WSL.
use super::*;
use futures::future::Shared;
use std::process::Stdio;

/// Chats, worktrees and builds need room. Below the first SQLite may already
/// fail to write; below the second an agent's build can use up the rest.
const DISK_FULL: u64 = 1_000_000_000;
const DISK_LOW: u64 = 5_000_000_000;

pub(super) async fn data_folder(data_dir: &Path, l10n: &Localizer) -> Finding {
    let folder = data_dir.to_owned();
    match blocking(move || usable(&folder)).await.flatten() {
        Some(true) => fine(m::data_ready(l10n)),
        Some(false) => problem(m::data_denied(l10n), m::fix_data(l10n)),
        None => fine(m::data_missing(l10n)),
    }
}

/// Whether this user can use `folder`, asked without writing to it. `None`
/// when nothing is there.
fn usable(folder: &Path) -> Option<bool> {
    let metadata = match std::fs::metadata(folder) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(_) => return Some(false),
        Ok(metadata) => metadata,
    };
    #[cfg(unix)]
    let allowed = {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(folder.as_os_str().as_bytes()).ok()?;
        // SAFETY: `path` ends in a zero and outlives the call.
        unsafe { libc::access(path.as_ptr(), libc::R_OK | libc::W_OK | libc::X_OK) == 0 }
    };
    #[cfg(not(unix))]
    let allowed = !metadata.permissions().readonly() && std::fs::read_dir(folder).is_ok();
    Some(metadata.is_dir() && allowed)
}

pub(super) async fn disk_space(data_dir: &Path, l10n: &Localizer) -> Finding {
    let folder = data_dir.to_owned();
    let space = blocking(move || crate::machine_resources::disk(existing(&folder)?)).await;
    let Some((used, total)) = space.flatten() else {
        return warning(m::disk_unknown(l10n), m::fix_data(l10n));
    };
    let free = total.saturating_sub(used);
    let detail = m::disk_free(l10n, crate::memory_watchdog::format_gb(free));
    match free {
        ..DISK_FULL => problem(detail, m::fix_disk(l10n)),
        ..DISK_LOW => warning(detail, m::fix_disk(l10n)),
        _ => fine(detail),
    }
}

pub(super) async fn git(path: Shared<BoxFuture<'static, ()>>, l10n: &Localizer) -> Finding {
    path.await;
    match version_of("git").await {
        Some(version) => fine(version),
        None => problem(
            m::tool_missing(l10n),
            m::fix_install(l10n, "https://git-scm.com/downloads"),
        ),
    }
}

pub(super) async fn github(path: Shared<BoxFuture<'static, ()>>, l10n: &Localizer) -> Finding {
    path.await;
    // `gh auth token` answers from this computer. The token goes nowhere.
    let (version, signed_in) = tokio::join!(
        version_of("gh"),
        run("gh", &["auth", "token", "--hostname", "github.com"], false),
    );
    match version {
        Some(version) if signed_in.is_some() => fine(m::agent_ready(l10n, version)),
        Some(version) => warning(
            m::agent_signed_out(l10n, version),
            m::fix_run(l10n, "gh auth login"),
        ),
        None => warning(
            m::tool_missing(l10n),
            m::fix_install(l10n, "https://cli.github.com"),
        ),
    }
}

/// `git version 2.43.0` and `gh version 2.45.0 (2026-01-01)`.
async fn version_of(program: &str) -> Option<String> {
    let output = run(program, &["--version"], true).await?;
    let version = output.split_whitespace().nth(2)?;
    version
        .starts_with(|c: char| c.is_ascii_digit())
        .then(|| version.to_owned())
}

/// What `program` printed when it succeeded, read only when `keep` asks.
async fn run(program: &str, arguments: &[&str], keep: bool) -> Option<String> {
    let mut command = tokio::process::Command::new(program);
    zuse_providers::compose_login_shell_path(&mut command);
    #[cfg(windows)]
    command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    let output = command
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(if keep { Stdio::piped() } else { Stdio::null() })
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

pub(super) async fn wsl(l10n: &Localizer) -> Option<Finding> {
    if !zuse_wsl::installed() {
        return cfg!(windows).then(|| fine(m::wsl_none(l10n)));
    }
    Some(match zuse_wsl::list(&zuse_wsl::Launcher::default()).await {
        Ok(found) => fine(m::wsl_ready(l10n, found.len().to_string())),
        Err(_) => warning(m::wsl_silent(l10n), m::fix_run(l10n, "wsl --update")),
    })
}
