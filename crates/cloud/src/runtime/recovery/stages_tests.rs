//! Reconciling a capture wake whose submission never got an answer.
use super::*;

#[test]
fn capture_stops_a_parked_runtime_before_launching_the_helper() {
    let plan = CapturePlan {
        operation_id: "archive-original".into(),
        workspace_id: "ws-bob".into(),
        source_machine_id: "machine-bob".into(),
        config: Zeroizing::new("{}".into()),
    };
    let (_, command) = capture_command(&plan);
    let stop = command
        .find(STOP_PARKED_RUNTIME)
        .expect("stop step present");
    let launch = command
        .find("launch-rust-recovery 'archive-original'")
        .unwrap();
    assert!(
        stop < launch,
        "the runtime is stopped before capture launches"
    );
    let checked = std::process::Command::new("sh")
        .args(["-n", "-c", &command])
        .status()
        .unwrap();
    assert!(checked.success(), "the capture command is valid shell");
}

/// Run the stop step against a fake supervisor (`ping` is its Python
/// source), without sudo. Returns (exit code, stderr).
fn run_stop_step(dir: &std::path::Path, ping: &str) -> (i32, String) {
    let supervisor = dir.join("runtime-supervisor.py");
    std::fs::write(&supervisor, ping).unwrap();
    let script = STOP_PARKED_RUNTIME
        .replace(
            "/usr/local/lib/zuse/runtime-supervisor.py",
            supervisor.to_str().unwrap(),
        )
        .replace("sudo -n -u zuse ", "");
    let out = std::process::Command::new("sh")
        .args(["-eu", "-c", &script])
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn the_stop_step_refuses_to_capture_when_liveness_is_unknown() {
    let dir = tempfile::tempdir().unwrap();
    for (ping, reason) in [
        // Alive but unnamed: it cannot be stopped.
        (
            "print('{\"childAlive\": true}')",
            "recovery_runtime_pid_unknown",
        ),
        // An unanswered ping does not prove no runtime is alive.
        (
            "raise SystemExit('runtime_supervisor_handoff_failed')",
            "recovery_supervisor_unreachable",
        ),
        ("print('not json')", "recovery_supervisor_unreachable"),
    ] {
        let (code, stderr) = run_stop_step(dir.path(), ping);
        assert_eq!(code, 75, "{ping}: {stderr}");
        assert_eq!(capture_launch_reason(stderr.as_bytes()), reason, "{ping}");
    }
}
