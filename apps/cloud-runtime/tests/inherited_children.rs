#![cfg(target_os = "linux")]
//! INVARIANT UPD-29: the runtime an update started ends the agents of the one
//! it replaced, before anything else. The program's other commands run beside
//! children that are not theirs and leave them alone.
use std::{path::Path, process::Command, time::Duration};

const CHILD: &str = "sleep 600 </dev/null >/dev/null 2>&1 & echo $! > child";

/// A shell with a child of its own becomes the program, as an update's exec does.
fn start(root: &Path, child: &str, arguments: &str) -> std::process::Child {
    let program = env!("CARGO_BIN_EXE_zuse-cloud-runtime");
    Command::new("sh")
        .args(["-c", &format!("{child}; exec {program} {arguments}")])
        .current_dir(root)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", root)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap()
}
fn child(root: &Path) -> Option<i32> {
    let id = std::fs::read_to_string(root.join("child")).ok()?;
    id.trim().parse().ok()
}
/// Runs, that is: not gone and not only waiting to be collected.
fn runs(pid: i32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|stat| stat.rsplit(") ").next().map(|rest| !rest.starts_with('Z')))
        .unwrap_or(false)
}

#[test]
fn a_starting_runtime_ends_the_agents_it_took_over() {
    let dir = tempfile::tempdir().unwrap();
    // It gets no further than this: it has no workspace to run.
    let mut runtime = start(dir.path(), CHILD, "");
    runtime.wait().unwrap();
    let agent = child(dir.path()).unwrap();
    let ended = (0..500).any(|_| {
        std::thread::sleep(Duration::from_millis(10));
        !runs(agent)
    });
    assert!(ended, "the agent of the replaced runtime still runs");
}
#[test]
fn another_command_leaves_its_callers_children_alone() {
    let dir = tempfile::tempdir().unwrap();
    assert!(
        start(dir.path(), CHILD, "project-cache-capabilities")
            .wait()
            .unwrap()
            .success()
    );
    let sibling = child(dir.path()).unwrap();
    assert!(runs(sibling));
    // SAFETY: ends the process this test started.
    unsafe { libc::kill(sibling, libc::SIGKILL) };
}
/// A terminal's shell ends with the update, as before. What a person left
/// running behind it goes on.
#[test]
fn what_runs_behind_a_terminal_goes_on() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("terminal"),
        "nohup sleep 600 </dev/null >/dev/null 2>&1 & echo $! > child; echo $$ > shell; wait",
    )
    .unwrap();
    let terminal =
        "script -qc 'sh terminal' /dev/null </dev/null & while [ ! -s shell ]; do sleep 0.05; done";
    start(dir.path(), terminal, "").wait().unwrap();
    let shell = std::fs::read_to_string(dir.path().join("shell")).unwrap();
    let shell = shell.trim().parse().unwrap();
    let ended = (0..500).any(|_| {
        std::thread::sleep(Duration::from_millis(10));
        !runs(shell)
    });
    assert!(ended, "the terminal's shell still runs");
    let job = child(dir.path()).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    assert!(runs(job), "the job left running ended with the update");
    // SAFETY: ends the process this test started.
    unsafe { libc::kill(job, libc::SIGKILL) };
}
