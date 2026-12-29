//! AcpHarness integration tests against the fake ACP agent in
//! `tests/fixtures/fake-acp.sh` (no real `grok` binary involved).

#![cfg(unix)]

use std::path::PathBuf;
use std::time::Duration;

use futures::StreamExt;
use tokio::sync::{mpsc, oneshot};

use zuse_protocol::{
    AgentEvent, DoneStatus, HarnessId, RunRequest, SandboxLevel, TodoItem, TodoStatus, ToolCall,
    UserInputAnswer,
};
use zuse_providers::{AcpHarness, CancellationToken, Harness, RunControls, SteerMessage};

fn fixture_path() -> PathBuf {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("fake-acp.sh");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755));
    }
    path
}

fn harness() -> AcpHarness {
    AcpHarness::grok().with_executable(fixture_path())
}

fn request(prompt: &str) -> RunRequest {
    RunRequest {
        plan: false,
        mcp: None,
        prompt: prompt.into(),
        harness: None,
        model: Some("grok-4.5".into()),
        reasoning: None,
        model_options: serde_json::Map::new(),
        cwd: "/tmp".into(),
        sandbox: SandboxLevel::DangerFullAccess,
        auto_approve: true,
        attachments: Vec::new(),
        worktree: None,
        resume: None,
    }
}

fn controls() -> (RunControls, mpsc::Sender<SteerMessage>, CancellationToken) {
    let (steer_tx, steer_rx) = mpsc::channel(8);
    let token = CancellationToken::new();
    let controls = RunControls {
        realtime: None,
        execution_lease: None,
        request_input: Box::new(move |questions| {
            let (tx, rx) = oneshot::channel();
            let answers: Vec<UserInputAnswer> = questions
                .iter()
                .map(|q| UserInputAnswer {
                    question_id: q.id.clone(),
                    labels: vec!["Yes".into()],
                    attachments: Vec::new(),
                })
                .collect();
            let _ = tx.send(answers);
            rx
        }),
        steering: steer_rx,
        interrupt: token.clone(),
        turn: Default::default(),
    };
    (controls, steer_tx, token)
}

async fn run_to_end(
    harness: &AcpHarness,
    req: RunRequest,
    controls: RunControls,
) -> Vec<AgentEvent> {
    let stream = harness.run(req, controls).await.expect("run starts");
    tokio::time::timeout(
        Duration::from_secs(10),
        stream.map(|r| r.expect("stream event")).collect::<Vec<_>>(),
    )
    .await
    .expect("run finished in time")
}

fn dones(events: &[AgentEvent]) -> Vec<(DoneStatus, Option<String>)> {
    events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Done { status, error, .. } => Some((*status, error.clone())),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn happy_path_maps_chunks_tools_diffs_plans_and_commands() {
    let (controls, _steer, _token) = controls();
    let events = run_to_end(&harness(), request("scenario:happy"), controls).await;

    // SessionStarted from session/new's id.
    assert!(
        events.iter().any(|e| matches!(
            e,
            AgentEvent::SessionStarted { harness, session_id, cwd, .. }
                if *harness == HarnessId::Grok && session_id == "s-1" && cwd == "/tmp"
        )),
        "{events:?}"
    );

    // Initialize-advertised commands surface before the turn.
    let commands: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::AvailableCommands { commands } => Some(commands.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(commands.len(), 2, "{events:?}");
    assert_eq!(commands[0][0].name, "compact");
    assert_eq!(commands[0][1].input_hint.as_deref(), Some("the goal"));
    // Mid-run advertisement replaces the list.
    assert_eq!(commands[1][0].name, "deep-research");

    // Chunks; the wrong-session and non-text chunks never surface.
    assert!(events.contains(&AgentEvent::TextDelta {
        text: "Hello".into()
    }));
    assert!(events.contains(&AgentEvent::ReasoningDelta {
        text: "thinking".into()
    }));
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, AgentEvent::TextDelta { text } if text.contains("WRONG"))),
        "{events:?}"
    );

    // Execute tool: pending opens the call, the completed update resolves it
    // with capped multi-line output (newlines preserved verbatim).
    assert!(events.contains(&AgentEvent::ToolCall {
        id: "t1".into(),
        call: ToolCall::Exec {
            command: "cargo test -p zuse-providers".into()
        },
    }));
    let exec_output = events
        .iter()
        .find_map(|e| match e {
            AgentEvent::ToolResult {
                id,
                is_error: false,
                output: Some(output),
                ..
            } if id == "t1" => Some(output.clone()),
            _ => None,
        })
        .expect("exec output present");
    assert!(exec_output.starts_with("   Compiling zuse-providers"));
    assert_eq!(exec_output.lines().count(), 6, "{exec_output:?}");

    // Edit tool: single-shot completed call carries the inline diff.
    assert!(events.contains(&AgentEvent::ToolCall {
        id: "t2".into(),
        call: ToolCall::EditFile {
            path: "/w/src/resolve.rs".into(),
            old_string: None,
            new_string: None,
        },
    }));
    let diff = events
        .iter()
        .find_map(|e| match e {
            AgentEvent::ToolResult {
                id,
                diff: Some(diff),
                ..
            } if id == "t2" => Some(diff.clone()),
            _ => None,
        })
        .expect("edit diff present");
    assert_eq!(diff.path, "/w/src/resolve.rs");
    assert!(
        diff.old_text
            .as_deref()
            .is_some_and(|t| t.contains(".filter(|p| p.exists())")),
        "{diff:?}"
    );
    assert!(diff.new_text.contains("split_paths"), "{diff:?}");

    // Plan → stable todo chip.
    assert!(events.contains(&AgentEvent::ToolCall {
        id: "acp-plan".into(),
        call: ToolCall::Todo {
            items: vec![
                TodoItem::new("read", TodoStatus::Completed),
                TodoItem::new("fix", TodoStatus::InProgress),
            ]
        },
    }));

    // Context occupancy has a dedicated event; billing usage stays separate.
    assert!(events.contains(&AgentEvent::ContextUsage {
        tokens: Some(1200),
        window: Some(500000)
    }));
    assert!(!events.iter().any(|e| matches!(e, AgentEvent::Usage { .. })));

    assert_eq!(dones(&events), vec![(DoneStatus::Completed, None)]);
}

#[tokio::test]
async fn full_access_permissions_allow_once_without_creating_a_persistent_rule() {
    let (controls, _steer, _token) = controls();
    let events = run_to_end(&harness(), request("scenario:permission"), controls).await;
    // The fixture refuses unless the harness selects the one-time allow.
    assert!(events.contains(&AgentEvent::TextDelta {
        text: "approved".into()
    }));
    assert_eq!(dones(&events), vec![(DoneStatus::Completed, None)]);
}

#[tokio::test]
async fn steering_extension_injects_mid_turn() {
    let (controls, steer, _token) = controls();
    let harness = harness();
    let stream = harness
        .run(request("scenario:steer-ext"), controls)
        .await
        .expect("run starts");
    let events = tokio::time::timeout(Duration::from_secs(10), async move {
        let mut events = Vec::new();
        let mut stream = stream;
        while let Some(ev) = stream.next().await {
            let ev = ev.expect("stream event");
            if matches!(ev, AgentEvent::TextDelta { ref text } if text == "first") {
                steer
                    .send(SteerMessage {
                        prompt: "redirect please".into(),
                        message_id: None,
                        attachments: Vec::new(),
                        config: None,
                    })
                    .await
                    .expect("steer sent");
            }
            events.push(ev);
        }
        events
    })
    .await
    .expect("run finished in time");

    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::Steered { .. })),
        "{events:?}"
    );
    assert!(events.contains(&AgentEvent::TextDelta {
        text: "steered".into()
    }));
    assert_eq!(dones(&events), vec![(DoneStatus::Completed, None)]);
}

#[tokio::test]
async fn rejected_steer_queues_and_delivers_at_the_turn_boundary() {
    let (controls, steer, _token) = controls();
    let harness = harness();
    let stream = harness
        .run(request("scenario:steer-queue"), controls)
        .await
        .expect("run starts");
    let events = tokio::time::timeout(Duration::from_secs(10), async move {
        let mut events = Vec::new();
        let mut stream = stream;
        let mut steer = Some(steer);
        while let Some(ev) = stream.next().await {
            let ev = ev.expect("stream event");
            if matches!(ev, AgentEvent::TextDelta { ref text } if text == "first")
                && let Some(steer) = &steer
            {
                steer
                    .send(SteerMessage {
                        prompt: "redirect please".into(),
                        message_id: None,
                        attachments: Vec::new(),
                        config: None,
                    })
                    .await
                    .expect("steer sent");
            }
            // Close the mailbox once the boundary turn streams so the
            // persistent session winds down and the stream ends.
            if matches!(ev, AgentEvent::TextDelta { ref text } if text == "boundary") {
                steer = None;
            }
            events.push(ev);
        }
        events
    })
    .await
    .expect("run finished in time");

    // First turn completes, then the queued steer becomes the boundary turn.
    assert_eq!(
        dones(&events),
        vec![(DoneStatus::Completed, None), (DoneStatus::Completed, None)],
        "{events:?}"
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::Steered { .. })),
        "{events:?}"
    );
    assert!(events.contains(&AgentEvent::TextDelta {
        text: "boundary".into()
    }));
}

#[tokio::test]
async fn interrupt_sends_session_cancel_and_ends_interrupted() {
    let (controls, _steer, token) = controls();
    let harness = harness();
    let stream = harness
        .run(request("scenario:interrupt"), controls)
        .await
        .expect("run starts");
    let events = tokio::time::timeout(Duration::from_secs(10), async move {
        let mut events = Vec::new();
        let mut stream = stream;
        while let Some(ev) = stream.next().await {
            let ev = ev.expect("stream event");
            if matches!(ev, AgentEvent::TextDelta { ref text } if text == "working") {
                token.cancel();
            }
            events.push(ev);
        }
        events
    })
    .await
    .expect("run finished in time");
    assert_eq!(dones(&events), vec![(DoneStatus::Interrupted, None)]);
}

#[tokio::test]
async fn resume_loads_the_session_and_drops_replayed_history() {
    let (controls, _steer, _token) = controls();
    let mut req = request("scenario:resumed");
    req.resume = Some("s-loaded".into());
    let events = run_to_end(&harness(), req, controls).await;
    // The 600-update replay is drained without surfacing…
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, AgentEvent::TextDelta { text } if text.contains("old reply"))),
        "{events:?}"
    );
    // …the loaded session id sticks, and the live turn still streams.
    assert!(events.iter().any(|e| matches!(
        e,
        AgentEvent::SessionStarted { session_id, .. } if session_id == "s-loaded"
    )));
    assert!(events.contains(&AgentEvent::TextDelta {
        text: "back again".into()
    }));
    assert_eq!(dones(&events), vec![(DoneStatus::Completed, None)]);
}

fn robust_harness() -> AcpHarness {
    AcpHarness::grok().with_executable(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake-robust-acp.py"),
    )
}

#[tokio::test]
async fn foreign_notifications_and_permissions_cannot_affect_parent_turn() {
    let (ctl, steer, _) = controls();
    drop(steer);
    let mut req = request("foreign");
    req.model = None;
    req.cwd = std::env::temp_dir().display().to_string();
    let events = run_to_end(&robust_harness(), req, ctl).await;
    let text: String = events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::TextDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(text, "foreign permission rejected");
    assert_eq!(dones(&events), vec![(DoneStatus::Completed, None)]);
}

#[tokio::test]
async fn access_modes_and_permissions_preserve_posture_and_session_ownership() {
    use std::sync::atomic::Ordering;
    for (profile, sandbox, auto_approve, answer, count) in [
        (
            "readonly",
            SandboxLevel::DangerFullAccess,
            true,
            Some("Allow once"),
            0,
        ),
        (
            "workspace",
            SandboxLevel::WorkspaceWrite,
            true,
            Some("Allow once"),
            1,
        ),
        (
            "workspace deny",
            SandboxLevel::WorkspaceWrite,
            false,
            Some("Reject"),
            1,
        ),
        (
            "full",
            SandboxLevel::DangerFullAccess,
            true,
            Some("Reject"),
            0,
        ),
        (
            "full-ask deny",
            SandboxLevel::DangerFullAccess,
            false,
            Some("Reject"),
            1,
        ),
        (
            "workspace dropped",
            SandboxLevel::WorkspaceWrite,
            false,
            None,
            1,
        ),
        (
            "workspace foreign",
            SandboxLevel::WorkspaceWrite,
            false,
            Some("Allow once"),
            0,
        ),
        (
            "workspace missing-owner",
            SandboxLevel::WorkspaceWrite,
            false,
            Some("Allow once"),
            0,
        ),
        (
            "full reject-only",
            SandboxLevel::DangerFullAccess,
            true,
            Some("Reject"),
            0,
        ),
    ] {
        let peer = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/acp-access.py");
        let agent = AcpHarness::grok().with_executable(peer);
        let (mut ctl, _steer, _token) = controls();
        let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = asked.clone();
        ctl.request_input = Box::new(move |questions| {
            seen.fetch_add(questions.len(), Ordering::SeqCst);
            let (tx, rx) = oneshot::channel();
            if let Some(answer) = answer {
                let _ = tx.send(
                    questions
                        .iter()
                        .map(|q| UserInputAnswer {
                            question_id: q.id.clone(),
                            labels: vec![answer.into()],
                            attachments: Vec::new(),
                        })
                        .collect(),
                );
            }
            rx
        });
        let mut req = request(&format!("access-policy {profile}"));
        req.sandbox = sandbox;
        req.auto_approve = auto_approve;
        req.plan = profile == "readonly";
        let events = run_to_end(&agent, req, ctl).await;
        assert_eq!(
            dones(&events),
            vec![(DoneStatus::Completed, None)],
            "{profile}: {events:?}"
        );
        assert_eq!(asked.load(Ordering::SeqCst), count, "{profile}");
    }
}

#[test]
fn access_posture_changes_do_not_reuse_or_reconfigure_an_acp_runtime() {
    let before = request("before");
    for (sandbox, plan, auto_approve) in [
        (before.sandbox, true, before.auto_approve),
        (SandboxLevel::WorkspaceWrite, false, true),
        (SandboxLevel::DangerFullAccess, false, false),
    ] {
        let mut after = before.clone();
        after.sandbox = sandbox;
        after.plan = plan;
        after.auto_approve = auto_approve;
        assert!(!harness().same_runtime(&before, &after));
        assert!(!harness().reconfigures_in_place(&before, &after));
    }
}

#[tokio::test]
async fn access_mode_rejection_stops_before_sending_the_prompt() {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir().unwrap();
    let peer = directory.path().join("reject-mode.py");
    let source = std::fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/acp-access.py"),
    )
    .unwrap();
    std::fs::write(&peer, source.replace("mode = frame[\"params\"][\"modeId\"]", "emit({\"id\":frame[\"id\"],\"error\":{\"code\":-32602,\"message\":\"mode change refused\"}})\n        break")).unwrap();
    std::fs::set_permissions(&peer, std::fs::Permissions::from_mode(0o755)).unwrap();
    let (mut ctl, _steer, _token) = controls();
    ctl.request_input = Box::new(|_| panic!("A rejected mode must not start tool execution"));
    let mut req = request("access-policy readonly");
    req.plan = true;
    let events = run_to_end(&AcpHarness::grok().with_executable(peer), req, ctl).await;
    assert!(
        dones(&events)
            .iter()
            .any(|(status, error)| *status == DoneStatus::Errored
                && error
                    .as_deref()
                    .is_some_and(|error| error.contains("mode change refused"))),
        "{events:?}"
    );
}

fn antigravity_harness() -> AcpHarness {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("fake-antigravity-acp.sh");
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755));
    }
    AcpHarness::antigravity().with_executable(path)
}

/// What a signed-in agy advertises is what the picker lists (a cloud
/// computer reports this same list), and a picked row and level run the
/// variant agy advertised for it.
#[tokio::test]
async fn antigravity_lists_what_agy_advertises_and_runs_the_picked_variant() {
    use zuse_protocol::ReasoningLevel::{High, Low, Medium};
    let harness = antigravity_harness();
    let models = harness
        .model_catalog(true)
        .await
        .expect("discovered")
        .models;
    let listed: Vec<_> = models
        .iter()
        .map(|m| (m.id.as_str(), m.label.as_str(), m.reasoning_levels.clone()))
        .collect();
    assert_eq!(
        listed,
        vec![
            ("gemini-4-neon", "Gemini 4 Neon", vec![Low, High]),
            (
                "gemini-3.7-flash",
                "Gemini 3.7 Flash",
                vec![Low, Medium, High]
            ),
            ("gemini-3.1-pro", "Gemini 3.1 Pro", vec![Low, High]),
        ]
    );

    let workspace = tempfile::tempdir().unwrap();
    let mut req = request("hi");
    req.model = Some("gemini-4-neon".into());
    req.reasoning = Some(Low);
    req.cwd = workspace.path().display().to_string();
    let (controls, _steer, _token) = controls();
    let events = run_to_end(&harness, req, controls).await;
    let text: String = events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::TextDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(text.contains("model=gemini-4-neon-low;"), "{events:?}");
}
