//! What the task runs: it starts the engine, and starts it again after a crash.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::Context;

use super::{CREATE_NO_WINDOW, DRAIN, NOT_INSTALLED};
use zuse_update::service::windows::{Definition, Folder, State, wait_until};

/// The log moves aside past this size when the engine starts.
const LOG_LIMIT: u64 = 10 * 1024 * 1024;

/// Keep the engine running until a command asks for its end.
pub fn run() -> anyhow::Result<()> {
    let folder = Folder::of_this_user()?;
    let definition = folder.definition()?.context(NOT_INSTALLED)?;
    let Some(_lock) = folder.claim()? else {
        return Ok(()); // Another supervisor has it.
    };
    let mut state = State {
        supervisor: std::process::id(),
        engine: None,
        restarts: 0,
        last_exit: None,
    };
    let mut delay = Duration::ZERO;
    loop {
        let started = Instant::now();
        let exit = match spawn(&definition) {
            Ok(mut engine) => {
                state.engine = Some(engine.id());
                folder.set_state(&state)?;
                supervise(&mut engine, &folder)?
            }
            Err(error) => {
                note(&definition.log, &format!("could not start Zuse: {error:#}"));
                Exit::Crashed(-1)
            }
        };
        state.engine = None;
        let wait = match exit {
            Exit::Stopped => break,
            // Zuse was asked to end, by the app for example. Like on the other
            // platforms, stay off until the next sign-in.
            Exit::Finished => {
                state.last_exit = Some(0);
                Duration::MAX
            }
            Exit::Crashed(code) => {
                state.last_exit = Some(code);
                state.restarts += 1;
                delay = restart_delay(delay, started.elapsed());
                note(
                    &definition.log,
                    &format!("Zuse ended with exit code {code}; starting it again"),
                );
                delay
            }
        };
        folder.set_state(&state)?;
        if wait_until(wait, || folder.stop_requested()) {
            break;
        }
    }
    folder.clear_state()?;
    folder.clear_stop()
}

enum Exit {
    Stopped,
    Finished,
    Crashed(i32),
}

fn supervise(engine: &mut Child, folder: &Folder) -> anyhow::Result<Exit> {
    let mut ended = None;
    wait_until(Duration::MAX, || {
        ended = engine.try_wait().transpose();
        ended.is_some() || folder.stop_requested()
    });
    if let Some(status) = ended {
        return Ok(match status?.code() {
            Some(0) => Exit::Finished,
            code => Exit::Crashed(code.unwrap_or(-1)),
        });
    }
    drop(engine.stdin.take());
    if !wait_until(DRAIN, || !matches!(engine.try_wait(), Ok(None))) {
        engine.kill()?;
        engine.wait()?;
    }
    Ok(Exit::Stopped)
}

fn spawn(definition: &Definition) -> anyhow::Result<Child> {
    let log = open_log(&definition.log)?;
    let mut command = Command::new(&definition.program);
    if let Some(home) = std::env::var_os("USERPROFILE") {
        command.current_dir(home);
    }
    command
        .arg("--stop-with-stdin")
        .args(&definition.arguments)
        .envs(definition.environment.iter().cloned())
        .stdin(Stdio::piped())
        .stdout(log.try_clone()?)
        .stderr(log)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .with_context(|| format!("running {}", definition.program.display()))
}

/// 5 seconds after a first crash, doubling to a minute while crashes follow
/// each other.
fn restart_delay(previous: Duration, lived: Duration) -> Duration {
    const FIRST: Duration = Duration::from_secs(5);
    const LAST: Duration = Duration::from_secs(60);
    if lived > LAST {
        FIRST
    } else {
        (previous * 2).clamp(FIRST, LAST)
    }
}

fn open_log(log: &Path) -> anyhow::Result<File> {
    if std::fs::metadata(log).is_ok_and(|file| file.len() > LOG_LIMIT) {
        let _ = std::fs::rename(log, rotated(log));
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .with_context(|| format!("opening {}", log.display()))
}

/// Where the previous part of the log goes.
pub fn rotated(log: &Path) -> PathBuf {
    log.with_extension("log.old")
}

/// Best effort: a full disk must not end the supervisor.
fn note(log: &Path, message: &str) {
    if let Ok(mut log) = open_log(log) {
        let _ = writeln!(log, "zuse daemon: {message}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_crashes_wait_longer_and_a_long_run_starts_over() {
        let secs = Duration::from_secs;
        let mut delay = Duration::ZERO;
        let mut waits = vec![];
        for _ in 0..6 {
            delay = restart_delay(delay, secs(1));
            waits.push(delay.as_secs());
        }
        assert_eq!(waits, [5, 10, 20, 40, 60, 60]);
        assert_eq!(restart_delay(delay, secs(3600)), secs(5));
    }
}
