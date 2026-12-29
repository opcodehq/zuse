//! The service on Windows: a scheduled task of the signed-in user.
//!
//! Agents need the user's profile, sign-ins (kept in the Windows credential
//! store) and tools. A Windows service has none of those without storing the
//! user's password, and only an administrator can install one. A task runs as
//! the user, starts when they sign in, and needs neither.
//!
//! The task runs [`run`], a small supervisor that starts the engine and starts
//! it again after a crash. The task also has a trigger every minute, which
//! Windows ignores while the supervisor runs, so a killed supervisor comes
//! back too. The engine ends when its stdin closes (`--stop-with-stdin`): the
//! supervisor closes it to stop the engine, and Windows closes it if the
//! supervisor dies, so an engine never outlives its supervisor.

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, ensure};

use super::{Service, captured_env, print_log_tail};
use task::Task;
use zuse_update::service::windows::{Definition, Folder, State, remove_file, wait_until};

mod supervisor;
mod task;

pub use supervisor::run;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// How long the engine may drain before it is ended.
const DRAIN: Duration = Duration::from_secs(30);
/// How long starting takes at most, with a cold disk and a virus scan.
const START: Duration = Duration::from_secs(20);
const NOT_INSTALLED: &str = "not installed — run `zuse daemon install` first";

pub fn install(data_dir: &Path, service: &Service) -> anyhow::Result<()> {
    let program = std::env::current_exe().context("resolving the zuse executable path")?;
    let folder = Folder::of_this_user()?;
    let task = Task::of_this_user()?;
    turn_off(&folder, &task)?;
    std::fs::create_dir_all(data_dir)?;
    let definition = Definition {
        arguments: service.arguments.clone(),
        environment: captured_env(),
        log: std::path::absolute(data_dir)?.join("daemon.log"),
        program,
    };
    folder.define(&definition)?;
    task.register(&definition.program, service.description())?;
    launch(&folder, &task)?;
    println!("Installed and started the scheduled task {}.", task.name);
    println!("It starts when you sign in to Windows.");
    println!(
        "Without a saved account the engine stays local-only; sign-in and restart are optional for sync."
    );
    println!("Logs: zuse daemon logs");
    Ok(())
}

pub fn uninstall() -> anyhow::Result<()> {
    let folder = Folder::of_this_user()?;
    let task = Task::of_this_user()?;
    turn_off(&folder, &task)?;
    if task.registered()? {
        task.delete()?;
    }
    let Some(definition) = folder.definition()? else {
        println!("Not installed.");
        return Ok(());
    };
    for log in [&definition.log, &supervisor::rotated(&definition.log)] {
        remove_file(log)?;
    }
    folder.remove()?;
    println!("Removed the scheduled task {}.", task.name);
    Ok(())
}

pub fn uninstall_own() -> anyhow::Result<()> {
    if is_own()? { uninstall() } else { Ok(()) }
}

/// After an update replaced this program: run the new one. Leaves a service
/// that is off alone.
pub fn restart_own() -> anyhow::Result<()> {
    if is_own()? && Folder::of_this_user()?.is_running() {
        restart()
    } else {
        Ok(())
    }
}

/// Whether the service runs this copy of Zuse.
fn is_own() -> anyhow::Result<bool> {
    let program = std::env::current_exe()?.canonicalize()?;
    Ok(Folder::of_this_user()?
        .definition()?
        .and_then(|definition| definition.program.canonicalize().ok())
        .is_some_and(|installed| installed == program))
}

pub fn start() -> anyhow::Result<()> {
    let (folder, task) = installed()?;
    launch(&folder, &task)?;
    println!("Started.");
    Ok(())
}

/// Fails when nothing was running, so Setup knows whether to start the
/// service again after an update.
pub fn stop() -> anyhow::Result<()> {
    let (folder, task) = installed()?;
    ensure!(turn_off(&folder, &task)?, "the service was not running");
    println!("Stopped. It stays off until `zuse daemon start`.");
    Ok(())
}

pub fn restart() -> anyhow::Result<()> {
    let (folder, task) = installed()?;
    halt(&folder, &task)?;
    launch(&folder, &task)?;
    println!("Restarted.");
    Ok(())
}

pub fn status() -> anyhow::Result<()> {
    let folder = Folder::of_this_user()?;
    let Some(definition) = folder.definition()? else {
        println!("Zuse service: not installed (`zuse daemon install`)");
        return Ok(());
    };
    let state = folder.state()?;
    let verdict = match state.as_ref().filter(|_| folder.is_running()) {
        None => "not running (`zuse daemon start`)".into(),
        Some(State {
            engine: Some(pid), ..
        }) => format!("running (pid {pid})"),
        Some(State {
            last_exit: Some(0), ..
        }) => "stopped by Zuse (`zuse daemon restart`)".into(),
        Some(_) => "waiting to start again (`zuse daemon logs`)".into(),
    };
    println!("Zuse service: {verdict}");
    println!(
        "  command = {} {}",
        definition.program.display(),
        definition.arguments.join(" ")
    );
    if let Some(state) = state {
        println!("  restarts = {}", state.restarts);
        if let Some(code) = state.last_exit {
            println!("  last exit code = {code}");
        }
    }
    println!("  log = {}", definition.log.display());
    Ok(())
}

pub fn logs(_data_dir: &Path) -> anyhow::Result<()> {
    let definition = Folder::of_this_user()?
        .definition()?
        .context(NOT_INSTALLED)?;
    print_log_tail(&definition.log)
}

fn installed() -> anyhow::Result<(Folder, Task)> {
    let folder = Folder::of_this_user()?;
    let task = Task::of_this_user()?;
    ensure!(
        folder.definition()?.is_some() && task.registered()?,
        NOT_INSTALLED
    );
    Ok((folder, task))
}

fn launch(folder: &Folder, task: &Task) -> anyhow::Result<()> {
    folder.clear_stop()?;
    task.enable(true)?;
    task.run()?;
    let running = || folder.is_running() && matches!(folder.state(), Ok(Some(_)));
    ensure!(
        wait_until(START, running),
        "the service did not start. It runs while you are signed in to Windows; \
         `zuse daemon logs` may say more"
    );
    Ok(())
}

/// [`halt`], and stay off: the task's next minute must not bring it back.
fn turn_off(folder: &Folder, task: &Task) -> anyhow::Result<bool> {
    if task.registered()? {
        task.enable(false)?;
    }
    halt(folder, task)
}

/// End the supervisor and its engine. Says whether there was one.
fn halt(folder: &Folder, task: &Task) -> anyhow::Result<bool> {
    if folder.is_running() {
        folder.request_stop()?;
        if !wait_until(DRAIN + START, || !folder.is_running()) {
            let state = folder.state()?;
            let _ = task.end();
            if let Some(state) = state {
                let _ = task::end_process_tree(state.supervisor);
            }
            ensure!(
                wait_until(START, || !folder.is_running()),
                "the service did not stop"
            );
        }
        folder.clear_state()?;
        return Ok(true);
    }
    // A killed supervisor leaves its state, and maybe an engine that is still
    // draining and holds the program file.
    let Some(state) = folder.state()? else {
        return Ok(false);
    };
    if let Some(engine) = state.engine {
        let _ = zuse_update::windows::wait_for_exit(engine);
    }
    folder.clear_state()?;
    Ok(true)
}
