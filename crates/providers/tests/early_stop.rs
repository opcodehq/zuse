//! A Stop that comes while an agent is still starting ends the turn, for every
//! agent: no text, one `Interrupted` end, and nothing of it left at work.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::StreamExt;
use tokio::sync::{mpsc, oneshot};
use zuse_protocol::{AgentEvent, DoneStatus, RunRequest, SandboxLevel};
use zuse_providers::{
    AcpHarness, CancellationToken, ClaudeHarness, CodexHarness, CursorHarness, Harness,
    MuseHarness, OpencodeHarness, PiHarness, RunControls,
};

const GRACE: Duration = Duration::from_millis(200);

/// An agent that starts and then never says a word, while a command of its
/// own keeps writing to a file. It answers only for its version, and writes
/// its process id beside itself. A look at its models runs no command.
fn silent_agent(dir: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let (source, agent) = (dir.join("source"), dir.join("agent"));
    std::fs::write(
        &source,
        "#!/bin/sh\ncase \"$*\" in *version*) echo 99.0.0; exit 0;; esac\n[ \"$*\" = models ] || (while :; do echo x >> \"$0.work\"; sleep 0.02; done) </dev/null >/dev/null 2>&1 &\necho $$ > \"$0.pid\"\nexec sleep 600\n",
    )
    .unwrap();
    // Copied by a child, so no fork of this process holds it open for writing
    // when it is run.
    let copied = std::process::Command::new("cp")
        .args([&source, &agent])
        .status();
    assert!(copied.unwrap().success());
    std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();
    agent
}

fn agents(exe: &Path, dir: &Path) -> Vec<(&'static str, Box<dyn Harness>)> {
    fn acp(agent: AcpHarness, exe: &Path) -> Box<dyn Harness> {
        Box::new(agent.with_executable(exe).with_graces(GRACE, GRACE))
    }
    vec![
        (
            "claude",
            Box::new(
                ClaudeHarness::new()
                    .with_executable(exe)
                    .with_graces(GRACE, GRACE),
            ),
        ),
        (
            "codex",
            Box::new(
                CodexHarness::new()
                    .with_executable(exe)
                    .with_graces(GRACE, GRACE),
            ),
        ),
        (
            "cursor",
            Box::new(
                CursorHarness::new()
                    .with_executable(exe)
                    .with_graces(GRACE, GRACE),
            ),
        ),
        (
            "pi",
            Box::new(
                PiHarness::new()
                    .with_executable(exe)
                    .with_agent_dir(dir.join("pi"))
                    .with_session_store(dir.join("pi-index"))
                    .with_graces(GRACE, GRACE),
            ),
        ),
        (
            "opencode",
            Box::new(
                OpencodeHarness::new()
                    .with_executable(exe)
                    .with_graces(GRACE, GRACE),
            ),
        ),
        (
            "muse",
            Box::new(
                MuseHarness::new()
                    .with_executable(exe)
                    .with_graces(GRACE, GRACE),
            ),
        ),
        ("grok", acp(AcpHarness::grok(), exe)),
        ("gemini", acp(AcpHarness::gemini(), exe)),
        ("kiro", acp(AcpHarness::kiro(), exe)),
        ("devin", acp(AcpHarness::devin(), exe)),
        ("hermes", acp(AcpHarness::hermes(), exe)),
        ("omp", acp(AcpHarness::omp(), exe)),
        ("antigravity", acp(AcpHarness::antigravity(), exe)),
    ]
}

fn request(cwd: &Path) -> RunRequest {
    RunRequest {
        plan: false,
        mcp: None,
        prompt: "write a long answer".into(),
        harness: None,
        model: None,
        reasoning: None,
        model_options: Default::default(),
        cwd: cwd.display().to_string(),
        sandbox: SandboxLevel::WorkspaceWrite,
        auto_approve: true,
        attachments: vec![],
        resume: None,
        worktree: None,
    }
}

/// Whatever a failed check left of an agent ends with the test.
struct Leftovers(PathBuf);
impl Drop for Leftovers {
    fn drop(&mut self) {
        let _ = std::process::Command::new("pkill")
            .args(["-9", "-f"])
            .arg(&self.0)
            .status();
    }
}

fn alive(pid: &str) -> bool {
    std::process::Command::new("kill")
        .args(["-0", pid])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

/// Run every agent, press Stop before it is started or once it has, and
/// return what went wrong, by agent.
async fn stopped(before_start: bool) -> Vec<String> {
    let mut wrong = Vec::new();
    for at in 0.. {
        let dir = tempfile::tempdir().unwrap();
        let exe = silent_agent(dir.path());
        let _leftovers = Leftovers(exe.clone());
        let Some((name, agent)) = agents(&exe, dir.path()).into_iter().nth(at) else {
            break;
        };
        let stop = CancellationToken::new();
        let (_steer, steering) = mpsc::channel(8);
        let controls = RunControls {
            realtime: None,
            execution_lease: None,
            steering,
            interrupt: stop.clone(),
            request_input: Box::new(|_| oneshot::channel().1),
            turn: Default::default(),
        };
        if before_start {
            stop.cancel();
        }
        let asked = request(dir.path());
        let turn = tokio::spawn(async move {
            let mut events = Vec::new();
            match zuse_providers::start(controls.interrupt.clone(), agent.run(asked, controls))
                .await
            {
                Ok(mut stream) => {
                    while let Some(event) = stream.next().await {
                        events.push(event.map_err(|error| error.to_string()));
                    }
                }
                Err(error) => events.push(Err(error.to_string())),
            }
            events
        });
        let pid = dir.path().join("agent.pid");
        let started = || std::fs::read_to_string(&pid).is_ok_and(|pid| pid.ends_with('\n'));
        if !before_start {
            let up = async {
                while !started() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            };
            if tokio::time::timeout(Duration::from_secs(10), up)
                .await
                .is_err()
            {
                wrong.push(format!("{name}: never started"));
                turn.abort();
                continue;
            }
            stop.cancel();
        }
        let Ok(events) = tokio::time::timeout(Duration::from_secs(8), turn).await else {
            wrong.push(format!("{name}: the Stop did nothing"));
            continue;
        };
        let events = events.unwrap();
        let ended: Vec<_> = events
            .iter()
            .filter(|event| !matches!(event, Ok(AgentEvent::SessionStarted { .. })))
            .collect();
        if !matches!(
            ended[..],
            [Ok(AgentEvent::Done {
                status: DoneStatus::Interrupted,
                error: None,
                ..
            })]
        ) {
            wrong.push(format!("{name}: {events:?}"));
        }
        if started() {
            let pid = std::fs::read_to_string(&pid).unwrap();
            let gone = async {
                while alive(pid.trim()) {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            if tokio::time::timeout(Duration::from_secs(5), gone)
                .await
                .is_err()
            {
                wrong.push(format!("{name}: its program still runs"));
            }
            let work = || std::fs::metadata(dir.path().join("agent.work")).map_or(0, |f| f.len());
            let settled = async {
                loop {
                    let before = work();
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    if work() == before {
                        break;
                    }
                }
            };
            if tokio::time::timeout(Duration::from_secs(5), settled)
                .await
                .is_err()
            {
                wrong.push(format!("{name}: it still changes files"));
            }
        }
    }
    wrong
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_while_an_agent_starts_ends_its_turn() {
    assert_eq!(stopped(false).await, Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_before_an_agent_starts_ends_its_turn() {
    assert_eq!(stopped(true).await, Vec::<String>::new());
}

/// Codex has the prompt and has not answered that it started on it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_before_codex_takes_the_turn_ends_its_program() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let agent = dir.path().join("agent");
    std::fs::write(
        &agent,
        r#"#!/usr/bin/env python3
import json, os, sys
if any("version" in arg for arg in sys.argv):
    print("codex-cli 99.0.0"); sys.exit()
for line in sys.stdin:
    ask = json.loads(line)
    if ask.get("method") == "turn/start":
        open(sys.argv[0] + ".pid", "w").write(f"{os.getpid()}\n")
    elif "id" in ask and "method" in ask:
        thread = {"thread": {"id": "thread"}} if ask["method"] == "thread/start" else {}
        print(json.dumps({"id": ask["id"], "result": thread}), flush=True)
"#,
    )
    .unwrap();
    std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();
    let _leftovers = Leftovers(agent.clone());
    let stop = CancellationToken::new();
    let (_steer, steering) = mpsc::channel(8);
    let controls = RunControls {
        realtime: None,
        execution_lease: None,
        steering,
        interrupt: stop.clone(),
        request_input: Box::new(|_| oneshot::channel().1),
        turn: Default::default(),
    };
    let codex = CodexHarness::new()
        .with_executable(&agent)
        .with_graces(GRACE, GRACE);
    let mut events = codex.run(request(dir.path()), controls).await.unwrap();
    let pid = dir.path().join("agent.pid");
    let taken = async {
        loop {
            match std::fs::read_to_string(&pid) {
                Ok(pid) if pid.ends_with('\n') => return pid,
                _ => tokio::time::sleep(Duration::from_millis(5)).await,
            }
        }
    };
    let pid = tokio::time::timeout(Duration::from_secs(10), taken)
        .await
        .expect("codex got the prompt");
    stop.cancel();
    let ended = async {
        loop {
            match events.next().await {
                Some(Ok(AgentEvent::Done { status, .. })) => return status,
                Some(_) => {}
                None => panic!("the turn has no end"),
            }
        }
    };
    let ended = tokio::time::timeout(Duration::from_secs(5), ended).await;
    assert_eq!(ended.expect("the Stop is heard"), DoneStatus::Interrupted);
    let gone = async {
        while alive(pid.trim()) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(5), gone)
        .await
        .expect("its program is gone");
}
