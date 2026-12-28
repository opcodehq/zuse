//! Whether the background service (`zuse daemon`) is installed and running,
//! asked of the system without changing anything.
use std::time::Duration;

#[cfg(windows)]
pub mod windows;

/// The system's own tools answer at once or not at all.
const PATIENCE: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceState {
    NotInstalled,
    Running,
    Stopped,
    /// It ended with an error, and may be starting over and over.
    Failed,
    /// The system has a service manager that didn't answer.
    Unknown,
}

/// `None` where Zuse has no background service: on Linux without systemd.
pub async fn state() -> Option<ServiceState> {
    if cfg!(target_os = "linux") {
        let output = run(
            "systemctl",
            &[
                "--user",
                "show",
                "zuse.service",
                "--property=LoadState,ActiveState,Result",
            ],
        )
        .await?;
        Some(output.map_or(ServiceState::Unknown, |text| systemd_state(&text)))
    } else if cfg!(target_os = "macos") {
        let Some(Some(uid)) = run("id", &["-u"]).await else {
            return Some(ServiceState::Unknown);
        };
        let target = format!("gui/{}/sh.zuse.app", uid.trim());
        Some(match run("launchctl", &["print", &target]).await? {
            Some(text) => launchd_state(&text),
            // Not loaded: `zuse daemon stop` takes it out, and leaves the file.
            None if launch_agent_exists() => ServiceState::Stopped,
            None => ServiceState::NotInstalled,
        })
    } else {
        #[cfg(windows)]
        {
            Some(windows::service_state().unwrap_or(ServiceState::Unknown))
        }
        #[cfg(not(windows))]
        {
            None
        }
    }
}

fn launch_agent_exists() -> bool {
    std::env::var_os("HOME").is_some_and(|home| {
        std::path::Path::new(&home)
            .join("Library/LaunchAgents/sh.zuse.app.plist")
            .exists()
    })
}

/// `None` when the program isn't there, `Some(None)` when it failed.
async fn run(program: &str, arguments: &[&str]) -> Option<Option<String>> {
    let output = tokio::process::Command::new(program)
        .args(arguments)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(PATIENCE, output).await {
        Ok(Ok(output)) => Some(
            output
                .status
                .success()
                .then(|| String::from_utf8_lossy(&output.stdout).into_owned()),
        ),
        Ok(Err(error)) if error.kind() == std::io::ErrorKind::NotFound => None,
        _ => Some(None),
    }
}

fn systemd_state(properties: &str) -> ServiceState {
    let property = |name: &str| {
        properties
            .lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix('='))
            .unwrap_or_default()
    };
    match (property("LoadState"), property("ActiveState")) {
        ("not-found", _) => ServiceState::NotInstalled,
        ("", _) | (_, "") => ServiceState::Unknown,
        // Between two tries after an error, systemd calls it activating.
        (_, "failed") => ServiceState::Failed,
        (_, "activating") if property("Result") != "success" => ServiceState::Failed,
        (_, "active" | "activating" | "reloading") => ServiceState::Running,
        _ => ServiceState::Stopped,
    }
}

fn launchd_state(print: &str) -> ServiceState {
    let field = |name: &str| {
        print
            .lines()
            .find_map(|line| line.trim().strip_prefix(name)?.strip_prefix(" = "))
    };
    match (field("state"), field("last exit code")) {
        (Some("running"), _) => ServiceState::Running,
        (_, None | Some("0" | "(never exited)")) => ServiceState::Stopped,
        _ => ServiceState::Failed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn systemd_says_whether_it_runs_stopped_or_failed() {
        for (load, active, result, state) in [
            ("loaded", "active", "success", ServiceState::Running),
            ("loaded", "inactive", "success", ServiceState::Stopped),
            ("loaded", "failed", "exit-code", ServiceState::Failed),
            ("loaded", "activating", "exit-code", ServiceState::Failed),
            ("loaded", "activating", "success", ServiceState::Running),
            (
                "not-found",
                "inactive",
                "success",
                ServiceState::NotInstalled,
            ),
        ] {
            let text = format!("Result={result}\nLoadState={load}\nActiveState={active}\n");
            assert_eq!(systemd_state(&text), state, "{text}");
        }
        assert_eq!(systemd_state(""), ServiceState::Unknown);
    }

    #[test]
    fn launchd_says_whether_it_runs_stopped_or_failed() {
        let print = |state: &str, exit: &str| {
            format!(
                "gui/501/sh.zuse.app = {{\n\tactive count = 1\n\tstate = {state}\n\
                 \tlast exit code = {exit}\n}}\n"
            )
        };
        for (text, state) in [
            (print("running", "(never exited)"), ServiceState::Running),
            (print("running", "1"), ServiceState::Running),
            (print("not running", "0"), ServiceState::Stopped),
            (
                print("spawn scheduled", "78: EX_CONFIG"),
                ServiceState::Failed,
            ),
        ] {
            assert_eq!(launchd_state(&text), state, "{text}");
        }
    }
}
