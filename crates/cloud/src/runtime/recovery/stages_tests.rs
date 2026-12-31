//! Reconciling a capture wake whose submission never got an answer.
use super::*;

#[test]
fn capture_stops_a_parked_runtime_before_launching_the_helper() {
    let plan = CapturePlan {
        operation_id: "archive-original".into(),
        workspace_id: "ws-bob".into(),
        source_machine_id: "machine-bob".into(),
        config: Zeroizing::new("{}".into()),
        leave_caches: true,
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
fn capture_leaves_agent_clis_out_and_opens_read_only_directories() {
    use std::os::unix::fs::PermissionsExt;
    let plan = CapturePlan {
        operation_id: "archive-original".into(),
        workspace_id: "ws-bob".into(),
        source_machine_id: "machine-bob".into(),
        config: Zeroizing::new("{}".into()),
        leave_caches: true,
    };
    let (_, command) = capture_command(&plan);
    let prepare = command.find(PREPARE_DISK).expect("prepare step present");
    assert!(command.find(STOP_PARKED_RUNTIME).unwrap() < prepare);
    assert!(prepare < command.find("launch-rust-recovery").unwrap());

    let home = tempfile::tempdir().unwrap();
    let mode = |path: &std::path::Path, mode: u32| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap()
    };
    let sealed = |relative: &str| {
        let file = home.path().join(relative);
        let dir = file.parent().unwrap();
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(&file, "text").unwrap();
        mode(&file, 0o444);
        mode(dir, 0o555);
        mode(dir.parent().unwrap(), 0o555);
        file
    };
    let cli = sealed(".zuse-data/harnesses/bundles/one/bin/agent");
    let kept = sealed("workspace/repository/cache/module/file");
    // The provider starts commands in a directory the task user cannot enter.
    let closed = tempfile::tempdir().unwrap();
    let script = PREPARE_DISK
        .replace("sudo -n -u zuse ", "")
        .replace("/home/zuse", home.path().to_str().unwrap());
    let ran = std::process::Command::new("sh")
        .args(["-eu", "-c", &format!("chmod 000 .\n{script}")])
        .current_dir(closed.path())
        .status()
        .unwrap();
    mode(closed.path(), 0o700);
    assert!(ran.success());
    assert!(!cli.exists() && home.path().join(".zuse-data").is_dir());
    let now = |path: &std::path::Path| path.metadata().unwrap().permissions().mode() & 0o777;
    assert_eq!(now(&kept), 0o444, "files keep their mode");
    for dir in kept.ancestors().skip(1).take(2) {
        assert_eq!(now(dir), 0o755);
    }
}

/// Installed packages and build output were most of the largest backups. What
/// a person may have made themselves always stays.
#[test]
fn an_archived_computer_is_backed_up_without_what_tools_make_again() {
    let mut plan = CapturePlan {
        operation_id: "archive-original".into(),
        workspace_id: "ws-bob".into(),
        source_machine_id: "machine-bob".into(),
        config: Zeroizing::new("{}".into()),
        leave_caches: true,
    };
    let (_, command) = capture_command(&plan);
    let leave = command.find(LEAVE_CACHES).expect("caches are left out");
    assert!(command.find(PREPARE_DISK).unwrap() < leave);
    assert!(leave < command.find("launch-rust-recovery").unwrap());
    // "Update computer" backs up a chat in use the same way.
    plan.leave_caches = false;
    assert!(!capture_command(&plan).1.contains(LEAVE_CACHES));

    let home = tempfile::tempdir().unwrap();
    let workspace = home.path().join("workspace");
    let put = |relative: &str, text: &str| {
        let file = workspace.join(relative);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    };
    let tag = "Signature: 8a477f597d28d172789f06886806bc55\n";
    let gone = [
        ("node_modules/a/index.js", "x"),
        ("web app/it's/node_modules/b/index.js", "x"),
        ("web app/.next/page", "x"),
        ("target/CACHEDIR.TAG", tag),
        ("target/debug/object", "x"),
    ];
    let kept = [
        ("src/main.rs", "x"),
        // Committed on purpose.
        ("vendored/node_modules/kept.js", "x"),
        // Another repository's checkout, which can hold work of its own.
        (".venv/src/dependency/.git/HEAD", "ref: refs/heads/mine"),
        (".venv/src/dependency/source.py", "x"),
        ("cache/CACHEDIR.TAG", tag),
        ("cache/linked/.git", "gitdir: /elsewhere"),
        ("build/mine", "x"),
        ("dist/mine", "x"),
        // A file of that name alone doesn't make a folder a cache.
        ("notes/CACHEDIR.TAG", "mine"),
        // A built application needs what is inside it.
        ("Some.app/Contents/node_modules/kept.js", "x"),
    ];
    for (file, text) in gone.iter().chain(&kept) {
        put(file, text);
    }
    for args in [
        &["init", "--quiet"][..],
        &[
            "add",
            "--force",
            "src/main.rs",
            "vendored/node_modules/kept.js",
        ],
    ] {
        let ran = std::process::Command::new("git")
            .arg("-C")
            .arg(&workspace)
            .args(args)
            .status()
            .unwrap();
        assert!(ran.success());
    }
    let run = || {
        let script = LEAVE_CACHES
            .replace("sudo -n -u zuse ", "")
            .replace("/home/zuse", home.path().to_str().unwrap());
        let ran = std::process::Command::new("sh")
            .args(["-eu", "-c", &script])
            .status()
            .unwrap();
        assert!(ran.success(), "never stops a backup");
    };
    run();
    for (file, _) in gone {
        assert!(!workspace.join(file).exists(), "{file} is made again");
    }
    for (file, _) in kept {
        assert!(workspace.join(file).is_file(), "{file} stays");
    }
    // Git can't say whether these are tracked, so they stay.
    std::fs::remove_dir_all(workspace.join(".git")).unwrap();
    put("node_modules/a/index.js", "x");
    run();
    assert!(workspace.join("node_modules/a/index.js").is_file());
    std::fs::remove_dir_all(&workspace).unwrap();
    run();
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
        leave_caches: true,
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
