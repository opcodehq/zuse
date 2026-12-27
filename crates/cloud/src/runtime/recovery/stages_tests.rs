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

/// The runtime seals the agent CLIs it downloads (0555 directories). Unpacking
/// a backup that records that mode cannot create anything inside them.
#[test]
fn capture_opens_read_only_directories_before_launching_the_helper() {
    use std::os::unix::fs::PermissionsExt;
    let plan = CapturePlan {
        operation_id: "archive-original".into(),
        workspace_id: "ws-bob".into(),
        source_machine_id: "machine-bob".into(),
        config: Zeroizing::new("{}".into()),
    };
    let (_, command) = capture_command(&plan);
    let open = command
        .find(OPEN_READ_ONLY_DIRECTORIES)
        .expect("open step present");
    assert!(command.find(STOP_PARKED_RUNTIME).unwrap() < open);
    assert!(open < command.find("launch-rust-recovery").unwrap());

    let home = tempfile::tempdir().unwrap();
    let bundle = home.path().join("data/harnesses/bundles/one");
    std::fs::create_dir_all(bundle.join("bin")).unwrap();
    std::fs::write(bundle.join("bin/agent"), "agent").unwrap();
    let mode =
        |path: &std::path::Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    for (path, sealed) in [
        (bundle.join("bin/agent"), 0o555),
        (bundle.join("bin"), 0o555),
        (bundle.clone(), 0o555),
    ] {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(sealed)).unwrap();
    }
    let script = OPEN_READ_ONLY_DIRECTORIES
        .replace("sudo -n -u zuse ", "")
        .replace("/home/zuse", home.path().to_str().unwrap());
    // The provider starts commands in a directory the task user cannot enter.
    let closed = tempfile::tempdir().unwrap();
    let ran = std::process::Command::new("sh")
        .args(["-eu", "-c", &format!("chmod 000 .\n{script}")])
        .current_dir(closed.path())
        .status()
        .unwrap();
    std::fs::set_permissions(closed.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(ran.success());
    assert_eq!(mode(&bundle), 0o755);
    assert_eq!(mode(&bundle.join("bin")), 0o755);
    assert_eq!(mode(&bundle.join("bin/agent")), 0o555, "files keep theirs");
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

#[test]
fn launch_reasons_name_codes_and_never_echo_other_guest_output() {
    for (stderr, reason) in [
        (
            "runtime_supervisor_runtime_not_quiesced\n",
            "runtime_supervisor_runtime_not_quiesced",
        ),
        (
            "recovery_parked_runtime_stopping\nsupervisor_recovery_cancelled\n",
            "supervisor_recovery_cancelled",
        ),
        ("sudo: a password is required\n", "sudo_refused"),
        (
            "Traceback (most recent call last):\n  File \"x\"\nKeyError: 'secret-value'\n",
            "supervisor_client_traceback",
        ),
        ("", "launch_output_empty"),
        ("  \n", "launch_output_empty"),
        (
            "rm: cannot remove '/tmp/zuse-recovery-op': No such file\n",
            "unclassified",
        ),
    ] {
        assert_eq!(
            capture_launch_reason(stderr.as_bytes()),
            reason,
            "{stderr:?}"
        );
    }
}

#[test]
fn capture_steps_name_their_failures() {
    let plan = CapturePlan {
        operation_id: "archive-original".into(),
        workspace_id: "ws-bob".into(),
        source_machine_id: "machine-bob".into(),
        config: Zeroizing::new("{}".into()),
    };
    let (_, command) = capture_command(&plan);
    for code in [
        "recovery_status_directory_failed",
        "recovery_config_install_failed",
        "recovery_config_cleanup_failed",
        "recovery_failed_marker_reset_failed",
    ] {
        assert!(
            command.contains(&format!("echo {code} >&2; exit 1;")),
            "{code}"
        );
    }
    // A failing step prints its code last, after the tool's own message.
    let script = command.replacen(
        "sudo -n install -d",
        "echo 'install: cannot create' >&2; false",
        1,
    );
    let out = std::process::Command::new("sh")
        .args(["-c", &script])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        capture_launch_reason(&out.stderr),
        "recovery_status_directory_failed"
    );
}

#[test]
fn capture_status_reports_the_helper_failure_code() {
    let dir = tempfile::tempdir().unwrap();
    let status = |dir: &std::path::Path| {
        let out = std::process::Command::new("sh")
            .args(["-c", CAPTURE_STATUS_SCRIPT, "sh", dir.to_str().unwrap()])
            .output()
            .unwrap();
        crate::providers::ExecResult {
            exit_code: out.status.code().unwrap_or(-1),
            stdout: out.stdout,
            stderr: out.stderr,
        }
    };
    assert_eq!(
        capture_status(&status(dir.path()), "m").unwrap(),
        CaptureStatus::Idle
    );
    for (marker, code) in [
        // Every launcher before this change writes the generic code.
        ("archive-upload-failed\n", "archive-upload-failed"),
        (
            "recovery_transport_rejected:503\n",
            "recovery_transport_rejected:503",
        ),
        ("recovery_source_changed", "recovery_source_changed"),
        ("", "unrecorded"),
        // Reduced to code characters before it is ever parsed or logged.
        ("Bad $(x)\nsecond line", "adx"),
    ] {
        std::fs::write(dir.path().join("failed"), marker).unwrap();
        let result = status(dir.path());
        let line = String::from_utf8(result.stdout.clone()).unwrap();
        assert_eq!(capture_failure_code(line.trim()), Some(code), "{marker:?}");
        assert_eq!(
            capture_status(&result, "m").unwrap(),
            CaptureStatus::Failed,
            "{marker:?}"
        );
    }
    std::fs::write(dir.path().join("uploaded"), "").unwrap();
    assert_eq!(
        capture_status(&status(dir.path()), "m").unwrap(),
        CaptureStatus::Uploaded
    );
    assert_eq!(capture_failure_code("failedx"), None);
    assert_eq!(capture_failure_code("failed"), Some("unrecorded"));
}
