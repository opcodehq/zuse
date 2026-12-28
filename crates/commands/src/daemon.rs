//! `zuse daemon …` — install/manage `zuse headless` (or, with `--serve`,
//! `zuse serve`) as a background service of the signed-in user: a systemd
//! **user** unit on Linux (the VPS deployment target), a launchd LaunchAgent
//! on macOS, a scheduled task on Windows. The service runs the current
//! executable with the `ZUSE_*` environment captured at install time, so
//! `ZUSE_EDGE_URL=… zuse daemon install` bakes that override in.
//!
//! Auth is decoupled: without a saved session the service remains up on the
//! local-only profile. `zuse login` and a service restart opt into sync.

#[cfg(not(windows))]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(not(windows))]
use unix as platform;
#[cfg(windows)]
use windows as platform;

pub use platform::{install, logs, restart, start, status, stop, uninstall};
#[cfg(windows)]
pub use platform::{restart_own, run, uninstall_own};

/// What the service keeps of the environment it was installed from.
const CAPTURED_ENV: &[&str] = &[
    // The engine spawns harness CLIs like `claude`, which the minimal default
    // PATH of launchd and systemd won't find. A scheduled task starts with the
    // user's own, which also has what they install later.
    #[cfg(not(windows))]
    "PATH",
    "ZUSE_DATA_DIR",
    "ZUSE_API_URL",
    "ZUSE_CLOUD_API_URL",
    "ZUSE_EDGE_URL",
    "ZUSE_EDGE_TOKEN",
    "ZUSE_ORG_ID",
    "ZUSE_WORKOS_CLIENT_ID",
    "ZUSE_WORKOS_API_BASE",
    "ZUSE_IPC_PORT",
    "ZUSE_CALLBACK_PORT",
    "ZUSE_HARNESS",
    "ZUSE_DEVICE_NAME",
    "ZUSE_LANGUAGE",
    "ZUSE_WEB_ASSETS",
    "ZUSE_PUBLIC_ORIGIN",
    "ZUSE_TLS_CERT",
    "ZUSE_TLS_KEY",
    "RUST_LOG",
];

/// What the service runs: `headless`, or `serve` and its flags.
pub struct Service {
    pub arguments: Vec<String>,
}
impl Service {
    fn description(&self) -> &'static str {
        if self.arguments.iter().any(|argument| argument == "serve") {
            "Zuse server"
        } else {
            "Zuse headless engine"
        }
    }
}

fn captured_env() -> Vec<(String, String)> {
    CAPTURED_ENV
        .iter()
        .filter_map(|key| std::env::var(key).ok().map(|v| (key.to_string(), v)))
        .collect()
}

fn xml_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// How much of the log `zuse daemon logs` shows.
const LOG_LINES: usize = 100;

/// The end of a service log that Zuse writes itself.
fn print_log_tail(log: &std::path::Path) -> anyhow::Result<()> {
    use anyhow::Context;
    use std::io::{Read, Seek, SeekFrom};
    const TAIL: u64 = 256 * 1024;
    let mut file =
        std::fs::File::open(log).with_context(|| format!("no service log at {}", log.display()))?;
    let start = file.metadata()?.len().saturating_sub(TAIL);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = vec![];
    file.take(TAIL).read_to_end(&mut bytes)?;
    println!(
        "{}",
        last_lines(&String::from_utf8_lossy(&bytes), LOG_LINES)
    );
    Ok(())
}

fn last_lines(text: &str, count: usize) -> String {
    let lines: Vec<_> = text.lines().collect();
    lines[lines.len().saturating_sub(count)..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_tail_keeps_the_newest_lines() {
        assert_eq!(last_lines("one\ntwo\nthree\n", 2), "two\nthree");
        assert_eq!(last_lines("one\n", 2), "one");
        assert_eq!(last_lines("", 2), "");
    }
}
