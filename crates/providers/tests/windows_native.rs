//! Windows-native ACP transport coverage. No npm download or credentials;
//! `.cmd`/`.bat` shims launch through a wrapped cmd.exe with literal arguments.
#![cfg(all(windows, feature = "native-fixture"))]

use futures::StreamExt;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use zuse_protocol::{AgentEvent, DoneStatus, HarnessId, RunRequest, SandboxLevel};
use zuse_providers::{AcpHarness, CancellationToken, Harness, RunControls};

struct ProcessHandle(*mut std::ffi::c_void);

#[link(name = "kernel32")]
unsafe extern "system" {
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut std::ffi::c_void;
    fn WaitForSingleObject(handle: *mut std::ffi::c_void, milliseconds: u32) -> u32;
    fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
}
impl ProcessHandle {
    fn open(pid: u32) -> Self {
        let handle = unsafe { OpenProcess(0x00100000, 0, pid) }; // SYNCHRONIZE
        assert!(
            !handle.is_null(),
            "open live fixture process: {}",
            std::io::Error::last_os_error()
        );
        Self(handle)
    }
    async fn assert_exited(&self) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while unsafe { WaitForSingleObject(self.0, 0) } != 0 {
            assert!(
                tokio::time::Instant::now() < deadline,
                "fixture process was not reaped"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}
impl Drop for ProcessHandle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

fn fixture(dir: &Path) -> PathBuf {
    let bin = dir.join("Native O'Brien 日本語 & space.exe");
    std::fs::copy(env!("CARGO_BIN_EXE_harness-native-fixture"), &bin).unwrap();
    bin
}
fn request(cwd: &Path, prompt: &str, resume: Option<&str>) -> RunRequest {
    RunRequest {
        plan: false,
        mcp: None,
        prompt: prompt.into(),
        harness: None,
        model: None,
        reasoning: None,
        model_options: serde_json::Map::new(),
        cwd: cwd.display().to_string(),
        sandbox: SandboxLevel::WorkspaceWrite,
        auto_approve: false,
        attachments: Vec::new(),
        worktree: None,
        resume: resume.map(str::to_owned),
    }
}

async fn exercise(prompt: &str, resume: Option<&str>) {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("Workspace O'Brien 日本語 & ! %");
    std::fs::create_dir(&cwd).unwrap();
    let harness = AcpHarness::grok().with_executable(fixture(dir.path()));
    let (steer_tx, steering) = mpsc::channel(4);
    let interrupt = CancellationToken::new();
    let controls = RunControls {
        realtime: None,
        execution_lease: None,
        request_input: Box::new(|_| {
            let (tx, rx) = oneshot::channel();
            let _ = tx.send(Vec::new());
            rx
        }),
        steering,
        interrupt: interrupt.clone(),
        turn: Default::default(),
    };
    let operation = async {
        let mut stream = harness
            .run(request(&cwd, prompt, resume), controls)
            .await
            .unwrap();
        let mut events = Vec::new();
        let mut peer = None;
        while let Some(event) = stream.next().await {
            let event = event.expect("native ACP event");
            if let AgentEvent::TextDelta { text } = &event {
                let echoed: Value = serde_json::from_str(text).expect("fixture echo");
                assert_eq!(echoed["prompt"], prompt);
                assert_eq!(Path::new(echoed["cwd"].as_str().unwrap()), cwd);
                assert_eq!(
                    echoed["argv"],
                    serde_json::json!(["--no-auto-update", "agent", "--no-leader", "stdio"])
                );
                if prompt == "wait-for-cancel" {
                    peer = Some(ProcessHandle::open(echoed["pid"].as_u64().unwrap() as u32));
                    interrupt.cancel();
                }
            }
            events.push(event);
        }
        assert!(
            events
                .iter()
                .any(|e| matches!(e, AgentEvent::TextDelta { .. })),
            "missing native echo: {events:?}"
        );
        let expected_session = resume.unwrap_or("native-session");
        assert!(events.iter().any(|e| matches!(e, AgentEvent::SessionStarted { session_id, .. } if session_id == expected_session)), "wrong session: {events:?}");
        let statuses: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                AgentEvent::Done { status, error, .. } => {
                    assert!(error.is_none(), "{error:?}");
                    Some(*status)
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            statuses,
            vec![if prompt == "wait-for-cancel" {
                DoneStatus::Interrupted
            } else {
                DoneStatus::Completed
            }]
        );
        if let Some(peer) = peer {
            peer.assert_exited().await;
        }
    };
    tokio::time::timeout(Duration::from_secs(12), operation)
        .await
        .expect("native session deadline");
    drop(steer_tx);
    assert!(
        !cwd.join("injected.txt").exists(),
        "prompt was interpreted by a shell"
    );
}

async fn exercise_tree(prompt: &str, drop_stream: bool) {
    let dir = tempfile::tempdir().unwrap();
    let harness = AcpHarness::grok()
        .with_executable(fixture(dir.path()))
        .with_graces(Duration::from_millis(100), Duration::from_millis(100));
    let (_steer, steering) = mpsc::channel(1);
    let interrupt = CancellationToken::new();
    let controls = RunControls {
        realtime: None,
        execution_lease: None,
        request_input: Box::new(|_| {
            let (_, rx) = oneshot::channel();
            rx
        }),
        steering,
        interrupt: interrupt.clone(),
        turn: Default::default(),
    };
    let mut stream = harness
        .run(request(dir.path(), prompt, None), controls)
        .await
        .unwrap();
    let handles = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(event) = stream.next().await {
            if let AgentEvent::TextDelta { text } = event.unwrap() {
                let value: Value = serde_json::from_str(&text).unwrap();
                let mut pids = vec![value["pid"].as_u64().unwrap() as u32];
                pids.extend(
                    value["descendants"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|v| v.as_u64().unwrap() as u32),
                );
                assert_eq!(pids.len(), 3);
                return pids
                    .into_iter()
                    .map(ProcessHandle::open)
                    .collect::<Vec<_>>();
            }
        }
        panic!("missing tree metadata");
    })
    .await
    .expect("tree startup deadline");
    if drop_stream {
        drop(stream);
    } else {
        interrupt.cancel();
        let mut statuses = Vec::new();
        tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(event) = stream.next().await {
                if let AgentEvent::Done { status, .. } = event.unwrap() {
                    statuses.push(status);
                }
            }
        })
        .await
        .expect("unresponsive agent must settle before fixture watchdog");
        assert_eq!(statuses, vec![DoneStatus::Interrupted]);
    }
    for handle in handles {
        handle.assert_exited().await;
    }
}

#[tokio::test]
async fn batch_arguments_resist_shell_interpretation() {
    use zuse_providers::process::Command;
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("shim 日本語 Ħ &!.cmd");
    std::fs::write(
        &script,
        format!(
            "@echo off\r\n\"{}\" --launch-report %*\r\n",
            env!("CARGO_BIN_EXE_harness-native-fixture")
        ),
    )
    .unwrap();
    let arguments = [
        "",
        "plain",
        "a b",
        "日本語 😀",
        "quote\"here",
        "trailing \\",
        "slashes\\\\\"quote",
        "%ZUSE_BATCH_ATTACK%",
        "!ZUSE_BATCH_ATTACK!",
        "a\"&echo injected>injected.txt&rem \"b",
        "& | < > ^ ( )",
        "{\"model\":\"a&b\"}",
    ];
    for arg in arguments {
        let output = tokio::time::timeout(
            Duration::from_secs(5),
            Command::new(&script)
                .arg(arg)
                .current_dir(dir.path())
                .env("ZUSE_BATCH_ATTACK", "EXPANDED&echo injected>injected.txt")
                .output(),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(
            !dir.path().join("injected.txt").exists(),
            "command injection: {arg:?}"
        );
        assert!(
            output.status.success(),
            "{arg:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(
            report["argv"],
            serde_json::json!([arg]),
            "argument changed: {arg:?}"
        );
    }
    for arg in [
        "line\nbreak",
        "line\rbreak",
        "\"\n&echo injected>injected.txt",
    ] {
        assert_eq!(
            Command::new(&script).arg(arg).spawn().unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput
        );
        assert!(!dir.path().join("injected.txt").exists());
    }
}
