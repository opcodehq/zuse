//! CodexHarness integration tests against the fake app server in
//! `tests/fixtures/fake-codex.sh` (no real `codex` binary involved).

#![cfg(unix)]

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::StreamExt;
use tokio::sync::{mpsc, oneshot};

use zuse_protocol::{
    AgentEvent, DoneStatus, HarnessId, ReasoningLevel, RunRequest, SandboxLevel, TodoItem,
    TodoStatus, ToolCall, UserInputAnswer, UserInputQuestion,
};
use zuse_providers::{
    CancellationToken, CodexHarness, Harness, HarnessError, RunControls, SteerMessage,
};

fn fixture_path() -> PathBuf {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("fake-codex.sh");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755));
    }
    path
}

/// Install a fake executable at `path` without ever opening it for writing in
/// this process. Tests run in parallel threads, and a fork from another test
/// inherits any open write descriptor until its exec; exec of the fake then
/// fails with ETXTBSY. Copying through a short-lived child keeps the
/// descriptor out of every fork of this process, and the child has exited
/// before the fake is first executed.
fn install_executable(path: &std::path::Path, source: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    let status = std::process::Command::new("cp")
        .arg(source)
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success(), "copy {} failed", source.display());
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Write a generated fake executable; see [`install_executable`].
fn write_executable(path: &std::path::Path, contents: &str) {
    let source = path.with_extension("source");
    std::fs::write(&source, contents).unwrap();
    install_executable(path, &source);
}

fn harness() -> CodexHarness {
    CodexHarness::new().with_executable(fixture_path())
}

fn request(prompt: &str) -> RunRequest {
    RunRequest {
        plan: false,
        mcp: None,
        prompt: prompt.into(),
        harness: None,
        model: Some("gpt-5.6-sol".into()),
        reasoning: Some(ReasoningLevel::Ultra),
        model_options: serde_json::Map::new(),
        cwd: String::new(),
        sandbox: SandboxLevel::WorkspaceWrite,
        auto_approve: true,
        attachments: Vec::new(),
        worktree: None,
        resume: None,
    }
}

/// Controls whose `request_input` answers every question with `answer_label`.
fn controls(
    answer_label: &'static str,
) -> (RunControls, mpsc::Sender<SteerMessage>, CancellationToken) {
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
                    labels: vec![answer_label.into()],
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
    harness: &CodexHarness,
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

#[tokio::test]
async fn happy_path_maps_deltas_items_usage_and_done() {
    let (controls, _steer, _token) = controls("Yes");
    let mut req = request("scenario:happy");
    req.cwd = "/tmp".into();
    req.model_options.insert(
        "serviceTier".into(),
        serde_json::Value::String("fast".into()),
    );
    let events = run_to_end(&harness(), req, controls).await;

    // SessionStarted from thread/start's thread id.
    let starts: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::SessionStarted {
                harness,
                model,
                cwd,
                session_id,
                ..
            } => Some((harness, model, cwd, session_id)),
            _ => None,
        })
        .collect();
    assert_eq!(starts.len(), 1, "{events:?}");
    let (h, model, cwd, session_id) = starts[0];
    assert_eq!(*h, HarnessId::Codex);
    assert_eq!(model, "gpt-5.6-sol");
    assert_eq!(cwd, "/tmp");
    assert_eq!(session_id, "th-1");

    // Deltas — both wire spellings accepted.
    assert!(events.contains(&AgentEvent::TextDelta {
        text: "Hello".into()
    }));
    assert!(events.contains(&AgentEvent::ReasoningDelta {
        text: "thinking hard".into()
    }));
    assert!(events.contains(&AgentEvent::ReasoningDelta {
        text: "summary".into()
    }));

    // commandExecution: ToolCall at started only, exit code 1 => error result.
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, AgentEvent::ToolCall { id, .. } if id == "c1"))
            .count(),
        1
    );
    assert!(events.contains(&AgentEvent::ToolCall {
        id: "c1".into(),
        call: ToolCall::Exec {
            command: "ls -la".into()
        },
    }));
    assert!(events.contains(&AgentEvent::ToolResult {
        id: "c1".into(),
        is_error: true,
        output: None,
        diff: None,
    }));

    // fileChange (single add): WriteFile, refreshed at completion.
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(
                e,
                AgentEvent::ToolCall {
                    id,
                    call: ToolCall::WriteFile { path, content: None }
                } if id == "f1" && path == "/tmp/new.rs"
            ))
            .count(),
        2,
        "started + completion-refresh: {events:?}"
    );
    assert!(events.contains(&AgentEvent::ToolResult {
        id: "f1".into(),
        is_error: false,
        output: None,
        diff: None,
    }));

    // mcpToolCall with failed status.
    assert!(events.contains(&AgentEvent::ToolCall {
        id: "mcp1".into(),
        call: ToolCall::Mcp {
            server: "linear".into(),
            tool: "search".into(),
            input: Some(serde_json::json!({"q": "bug"})),
        },
    }));
    assert!(events.contains(&AgentEvent::ToolResult {
        id: "mcp1".into(),
        is_error: true,
        output: None,
        diff: None,
    }));

    // webSearch lifecycle.
    assert!(events.contains(&AgentEvent::ToolCall {
        id: "w1".into(),
        call: ToolCall::WebSearch {
            query: "rust".into()
        },
    }));
    assert!(events.contains(&AgentEvent::ToolResult {
        id: "w1".into(),
        is_error: false,
        output: None,
        diff: None,
    }));

    // Completion-only todoList still opens and closes the lifecycle.
    assert!(events.contains(&AgentEvent::ToolCall {
        id: "td1".into(),
        call: ToolCall::Todo {
            items: vec![
                TodoItem::new("a", TodoStatus::Completed),
                TodoItem::new("b", TodoStatus::Pending),
            ]
        },
    }));
    assert!(events.contains(&AgentEvent::ToolResult {
        id: "td1".into(),
        is_error: false,
        output: None,
        diff: None,
    }));

    // Streamed agentMessage must not re-emit its completed text…
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, AgentEvent::TextDelta { text } if text == "Hello world")),
        "streamed message text re-emitted: {events:?}"
    );
    // …but a never-streamed one falls back to the completed text.
    assert!(events.contains(&AgentEvent::TextDelta {
        text: "unstreamed tail".into()
    }));
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, AgentEvent::AssistantMessageCompleted { .. }))
            .count(),
        2
    );

    // Usage rides just before the terminal Done.
    let usage_pos = events
        .iter()
        .position(|e| {
            matches!(
                e,
                AgentEvent::Usage {
                    input_tokens: 42,
                    output_tokens: 7
                }
            )
        })
        .expect("usage emitted");
    let done_pos = events
        .iter()
        .position(|e| matches!(e, AgentEvent::Done { .. }))
        .expect("done emitted");
    assert!(usage_pos < done_pos);
    assert_eq!(
        events.last(),
        Some(&AgentEvent::Done {
            status: DoneStatus::Completed,
            result: None,
            error: None,
            session_id: Some("th-1".into()),
        })
    );
}

#[tokio::test]
async fn steering_uses_turn_steer_with_expected_turn_id() {
    let (controls, steer, _token) = controls("Yes");
    steer
        .send(SteerMessage {
            prompt: "redirect please".into(),
            message_id: None,
            attachments: Vec::new(),
            config: None,
        })
        .await
        .expect("steer queued");
    let events = run_to_end(&harness(), request("scenario:steer"), controls).await;

    let steered = events
        .iter()
        .find_map(|e| match e {
            AgentEvent::Steered {
                assistant_message_id,
                next_assistant_message_id,
                ..
            } => Some((
                assistant_message_id.clone(),
                next_assistant_message_id.clone(),
            )),
            _ => None,
        })
        .expect("Steered emitted: {events:?}");
    assert!(steered.0.is_some() && steered.1.is_some());
    assert_ne!(steered.0, steered.1);

    // The fake only emits this delta after verifying expectedTurnId + text.
    assert!(events.contains(&AgentEvent::TextDelta {
        text: "steered".into()
    }));
    assert_eq!(
        events.last(),
        Some(&AgentEvent::Done {
            status: DoneStatus::Completed,
            result: None,
            error: None,
            session_id: Some("th-1".into()),
        })
    );
}

#[tokio::test]
async fn rejected_steer_falls_back_to_a_follow_up_turn() {
    let (controls, steer, _token) = controls("Yes");
    steer
        .send(SteerMessage {
            prompt: format!(
                "redirect please {}",
                zuse_protocol::invocation::Invocation::Skill {
                    command: None,
                    name: "review".into(),
                    path: "/repo/followup/SKILL.md".into(),
                }
                .link()
            ),
            message_id: None,
            attachments: Vec::new(),
            config: None,
        })
        .await
        .expect("steer queued");
    let events = run_to_end(&harness(), request("scenario:steer-race"), controls).await;

    // Two turns: the raced one completes, then the fallback carries the steer.
    let dones: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::Done { status, .. } => Some(*status),
            _ => None,
        })
        .collect();
    assert_eq!(
        dones,
        vec![DoneStatus::Completed, DoneStatus::Completed],
        "{events:?}"
    );
    let steered_pos = events
        .iter()
        .position(|e| matches!(e, AgentEvent::Steered { .. }))
        .expect("Steered emitted on fallback");
    let first_done_pos = events
        .iter()
        .position(|e| matches!(e, AgentEvent::Done { .. }))
        .expect("first done");
    assert!(
        first_done_pos < steered_pos,
        "fallback turn starts after the raced turn ends: {events:?}"
    );
    // Only emitted by the fake when the fallback turn/start carried the text.
    assert!(events.contains(&AgentEvent::TextDelta {
        text: "fallback".into()
    }));
}

#[tokio::test]
async fn approval_no_answer_becomes_decline() {
    let (controls, _steer, _token) = controls("No");
    let mut req = request("scenario:decline");
    req.auto_approve = false;
    let events = run_to_end(&harness(), req, controls).await;

    // The fake only completes the turn after seeing the decline decision.
    assert!(
        matches!(
            events.last(),
            Some(AgentEvent::Done {
                status: DoneStatus::Completed,
                ..
            })
        ),
        "{events:?}"
    );
}

#[tokio::test]
async fn interrupt_sends_turn_interrupt_and_maps_aborted() {
    let (controls, _steer, token) = controls("Yes");
    let mut stream = harness()
        .run(request("scenario:interrupt"), controls)
        .await
        .expect("run starts");

    let events = tokio::time::timeout(Duration::from_secs(10), async move {
        let mut events = Vec::new();
        while let Some(ev) = stream.next().await {
            let ev = ev.expect("stream event");
            if matches!(&ev, AgentEvent::TextDelta { text } if text == "working") {
                token.cancel(); // interrupt mid-turn
            }
            events.push(ev);
        }
        events
    })
    .await
    .expect("interrupt completed in time");

    assert_eq!(
        events.last(),
        Some(&AgentEvent::Done {
            status: DoneStatus::Interrupted,
            result: None,
            error: None,
            session_id: Some("th-1".into()),
        })
    );
}

#[tokio::test]
async fn v1_spawns_bind_children_and_controls_do_not_create_agents() {
    let (controls, _steer, _token) = controls("Yes");
    let events = run_to_end(&harness(), request("scenario:v1-subagents"), controls).await;
    let spawns: std::collections::HashSet<_> = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::ToolCall { id, call } if call.is_subagent_spawn() => Some(id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        spawns,
        std::collections::HashSet::from(["spawn-alpha", "spawn-beta"])
    );
    for e in &events {
        if let AgentEvent::Subagent {
            parent_tool_use_id, ..
        } = e
        {
            assert!(spawns.contains(parent_tool_use_id.as_str()), "{e:?}");
        }
    }
    for (owner, text) in [
        ("spawn-alpha", "alpha answer"),
        ("spawn-beta", "beta answer"),
    ] {
        assert!(events.iter().any(|e| matches!(e,
            AgentEvent::Subagent { parent_tool_use_id, event }
            if parent_tool_use_id == owner && matches!(event.as_ref(), AgentEvent::TextDelta { text: t } if t == text)
        )));
    }
    assert!(events.iter().any(|e| matches!(e,
        AgentEvent::Subagent { parent_tool_use_id, event }
        if parent_tool_use_id == "spawn-beta" && matches!(event.as_ref(), AgentEvent::ToolCall { id, .. } if id == "beta-tool")
    )));
    assert!(events.iter().any(|e| matches!(e,
        AgentEvent::Subagent { parent_tool_use_id, event }
        if parent_tool_use_id == "spawn-beta" && matches!(event.as_ref(), AgentEvent::UserMessage { text } if text == "Also check gamma")
    )));
    assert_eq!(events.iter().filter(|e| matches!(e, AgentEvent::Subagent { event, .. } if matches!(event.as_ref(), AgentEvent::Done { .. }))).count(), 2);
    let parent: String = events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::TextDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(parent, "parent answer");
}

#[tokio::test]
async fn child_thread_routing_tags_and_never_settles_parent() {
    let (controls, _steer, _token) = controls("Yes");
    let events = run_to_end(&harness(), request("scenario:subagent"), controls).await;

    // Exactly one Done — the child's turn/completed must NOT settle the
    // parent turn (the swallowed-catch-all bug class this table exists for).
    let dones: Vec<usize> = events
        .iter()
        .enumerate()
        .filter_map(|(i, e)| matches!(e, AgentEvent::Done { .. }).then_some(i))
        .collect();
    assert_eq!(dones.len(), 1, "one parent Done only: {events:?}");

    // Parent output that follows the child's turn/completed still streams.
    let late_parent = events
        .iter()
        .position(|e| matches!(e, AgentEvent::TextDelta { text } if text == "parent still going"))
        .expect("parent delta after child turn end");
    assert!(late_parent < dones[0]);

    // The spawn chip lives on the parent feed, named from the agent path,
    // and resolves when the activity completes.
    assert!(events.iter().any(|e| matches!(
        e,
        AgentEvent::ToolCall { id, call: ToolCall::Unknown { name, .. } }
            if id == "call_alpha" && name == "Agent: alpha"
    )));
    assert!(events.iter().any(
        |e| matches!(e, AgentEvent::ToolResult { id, is_error: false, .. } if id == "call_alpha")
    ));
    // The root's own subAgentActivity produces no chip.
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, AgentEvent::ToolCall { id, .. } if id == "call_root")),
        "root self-activity must not register or render: {events:?}"
    );

    // Child deltas and items arrive tagged with the spawn call id — never
    // bare (child threads stream deltas on this wire; live-verified 0.146.1).
    assert!(events.contains(&AgentEvent::Subagent {
        parent_tool_use_id: "call_alpha".into(),
        event: Box::new(AgentEvent::TextDelta {
            text: "child says hi".into()
        }),
    }));
    assert!(events.contains(&AgentEvent::Subagent {
        parent_tool_use_id: "call_alpha".into(),
        event: Box::new(AgentEvent::ToolCall {
            id: "cs1".into(),
            call: ToolCall::Exec {
                command: "echo hi".into()
            },
        }),
    }));
    assert!(events.contains(&AgentEvent::Subagent {
        parent_tool_use_id: "call_alpha".into(),
        event: Box::new(AgentEvent::ToolResult {
            id: "cs1".into(),
            is_error: false,
            output: None,
            diff: None,
        }),
    }));
    // The parent's steer (a userMessage item on the CHILD thread) arrives as
    // exactly one tagged UserMessage — completed only, never doubled by the
    // started lifecycle event, never leaked untagged.
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(
                e,
                AgentEvent::Subagent { parent_tool_use_id, event }
                    if parent_tool_use_id == "call_alpha"
                        && matches!(event.as_ref(), AgentEvent::UserMessage { text } if text == "also check the rebuild")
            ))
            .count(),
        1,
        "{events:?}"
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, AgentEvent::UserMessage { .. })),
        "steer leaked into the parent feed: {events:?}"
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, AgentEvent::ToolCall { id, .. } if id == "cs1")),
        "child tool call leaked into the parent feed: {events:?}"
    );

    // The child's turn/completed (and later thread/closed) become tagged
    // terminal events — real fan-outs never call close_agent, so the turn
    // end is what flips the chip off "running".
    assert!(
        events
            .iter()
            .filter(|e| matches!(
                e,
                AgentEvent::Subagent { parent_tool_use_id, event }
                    if parent_tool_use_id == "call_alpha"
                        && matches!(event.as_ref(), AgentEvent::Done { status: DoneStatus::Completed, .. })
            ))
            .count()
            >= 1,
        "{events:?}"
    );
    // The tagged terminal must arrive from turn/completed — BEFORE the
    // parent delta that follows it in the script (not only at thread/closed).
    let child_done = events
        .iter()
        .position(|e| {
            matches!(
                e,
                AgentEvent::Subagent { parent_tool_use_id, event }
                    if parent_tool_use_id == "call_alpha"
                        && matches!(event.as_ref(), AgentEvent::Done { .. })
            )
        })
        .expect("tagged done");
    let late_parent_delta = events
        .iter()
        .position(|e| matches!(e, AgentEvent::TextDelta { text } if text == "parent still going"))
        .expect("parent delta");
    assert!(child_done < late_parent_delta, "{events:?}");
}

// ---------------------------------------------------------------------------
// Slash-command discovery
// ---------------------------------------------------------------------------

#[tokio::test]
async fn title_run_preserves_read_only_and_replaces_coding_instructions() {
    let (controls, _steer, token) = controls("Yes");
    let stream = harness()
        .run_title(request("scenario:title"), controls)
        .await
        .unwrap();
    let events = tokio::time::timeout(Duration::from_secs(10), async {
        let mut stream = stream;
        let mut events = Vec::new();
        while let Some(event) = stream.next().await {
            let event = event.unwrap();
            let done = matches!(event, AgentEvent::Done { .. });
            events.push(event);
            if done {
                break;
            }
        }
        events
    })
    .await
    .unwrap();
    token.cancel();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, AgentEvent::TextDelta { text } if text == "Fix Login Flow")),
        "{events:?}"
    );
    assert!(
        events.iter().any(|e| matches!(
            e,
            AgentEvent::Done {
                status: DoneStatus::Completed,
                ..
            }
        )),
        "{events:?}"
    );
}

#[tokio::test]
async fn access_policy_preserves_sandbox_and_routes_only_explicit_approvals() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    for (profile, sandbox, auto_approve, answer, prompts) in [
        // Plan mode keeps the agent read only even under full access.
        (
            "readonly deny",
            SandboxLevel::DangerFullAccess,
            true,
            "Yes",
            0,
        ),
        ("workspace", SandboxLevel::WorkspaceWrite, true, "Yes", 1),
        (
            "workspace deny",
            SandboxLevel::WorkspaceWrite,
            false,
            "No",
            1,
        ),
        ("full", SandboxLevel::DangerFullAccess, true, "No", 0),
        (
            "full-ask deny",
            SandboxLevel::DangerFullAccess,
            false,
            "No",
            1,
        ),
    ] {
        let (mut control, _steer, _token) = controls(answer);
        let count = Arc::new(AtomicUsize::new(0));
        let seen = count.clone();
        let original = control.request_input;
        control.request_input = Box::new(move |questions| {
            seen.fetch_add(questions.len(), Ordering::SeqCst);
            original(questions)
        });
        let mut request = request(&format!("scenario:access-policy {profile}"));
        request.sandbox = sandbox;
        request.auto_approve = auto_approve;
        request.plan = profile.starts_with("readonly");
        let events = run_to_end(&harness(), request, control).await;
        assert!(
            events.iter().any(|event| matches!(
                event,
                AgentEvent::Done {
                    status: DoneStatus::Completed,
                    ..
                }
            )),
            "{profile}: {events:?}"
        );
        assert!(
            !events.iter().any(|event| matches!(
                event,
                AgentEvent::Done {
                    status: DoneStatus::Errored,
                    ..
                }
            )),
            "{profile}: {events:?}"
        );
        assert_eq!(count.load(Ordering::SeqCst), prompts, "{profile}");
    }
}

/// The frame codex-cli 0.174.0 sends to approve one MCP tool call.
fn mcp_tool_approval() -> serde_json::Value {
    serde_json::json!({
        "id": 901,
        "method": "mcpServer/elicitation/request",
        "params": {
            "threadId": "th-1",
            "turnId": "mcp-turn",
            "serverName": "zuse",
            "environmentId": null,
            "mode": "form",
            "_meta": {
                "codex_approval_kind": "mcp_tool_call",
                "persist": ["session", "always"],
                "tool_name": "desktop_status",
                "tool_description": "Report computer use status",
                "tool_params": {},
                "tool_params_display": []
            },
            "message": "Allow the zuse MCP server to run tool \"desktop_status\"?",
            "requestedSchema": {"type": "object", "properties": {}}
        }
    })
}

fn mcp_replies(dir: &std::path::Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(dir.join("replies.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .filter(|reply: &serde_json::Value| reply["id"] == 901)
        .collect()
}

fn mcp_request(
    dir: &std::path::Path,
    frame: &serde_json::Value,
    (sandbox, auto_approve, plan): (SandboxLevel, bool, bool),
) -> RunRequest {
    std::fs::write(dir.join("request.json"), frame.to_string()).unwrap();
    let mut req = request("scenario:mcp-elicitation");
    req.cwd = dir.display().to_string();
    req.sandbox = sandbox;
    req.auto_approve = auto_approve;
    req.plan = plan;
    req
}

/// Runs one elicitation to the end, answering any card with `answer`.
async fn mcp_elicitation(
    frame: &serde_json::Value,
    posture: (SandboxLevel, bool, bool),
    answer: &'static str,
) -> (serde_json::Value, Vec<UserInputQuestion>) {
    mcp_elicitation_with(None, frame, posture, answer).await
}

async fn mcp_elicitation_with(
    mcp: Option<zuse_protocol::McpServer>,
    frame: &serde_json::Value,
    posture: (SandboxLevel, bool, bool),
    answer: &'static str,
) -> (serde_json::Value, Vec<UserInputQuestion>) {
    let dir = tempfile::tempdir().unwrap();
    let (mut controls, _steer, _token) = controls(answer);
    let cards = Arc::new(Mutex::new(Vec::new()));
    let seen = cards.clone();
    let original = controls.request_input;
    controls.request_input = Box::new(move |questions| {
        seen.lock().unwrap().extend(questions.clone());
        original(questions)
    });
    let mut req = mcp_request(dir.path(), frame, posture);
    req.mcp = mcp;
    run_to_end(&harness(), req, controls).await;
    let mut replies = mcp_replies(dir.path());
    assert_eq!(replies.len(), 1, "exactly one reply: {replies:?}");
    let reply = replies.remove(0);
    assert!(reply.get("error").is_none(), "{reply}");
    let cards = cards.lock().unwrap().clone();
    (reply["result"].clone(), cards)
}

#[tokio::test]
async fn mcp_tool_approvals_follow_the_access_posture() {
    use SandboxLevel::{Auto, DangerFullAccess, WorkspaceWrite};
    let accept = serde_json::json!({"action": "accept", "content": {}});
    let decline = serde_json::json!({"action": "decline"});
    for (posture, answer, expected, cards) in [
        // Ask for approval, including a stale auto-approve flag.
        ((WorkspaceWrite, false, false), "Yes", &accept, 1),
        ((WorkspaceWrite, true, false), "Yes", &accept, 1),
        ((WorkspaceWrite, false, false), "No", &decline, 1),
        // Approve for me: what reaches the client is the reviewer's escalation.
        ((Auto, true, false), "Yes", &accept, 1),
        ((Auto, true, false), "No", &decline, 1),
        ((DangerFullAccess, false, false), "No", &decline, 1),
        // Full access never asks; plan mode never allows.
        ((DangerFullAccess, true, false), "No", &accept, 0),
        ((DangerFullAccess, true, true), "Yes", &decline, 0),
        ((WorkspaceWrite, false, true), "Yes", &decline, 0),
    ] {
        let (result, asked) = mcp_elicitation(&mcp_tool_approval(), posture, answer).await;
        assert_eq!(&result, expected, "{posture:?} {answer}");
        assert_eq!(asked.len(), cards, "{posture:?} {answer}");
        for card in asked {
            assert!(card.question.contains("desktop_status"), "{card:?}");
            assert_eq!(card.options, ["Yes", "No"]);
            assert!(card.approval.is_some(), "host rules must see the approval");
        }
    }
}

#[tokio::test]
async fn desktop_tools_allowed_in_settings_never_show_a_card() {
    use SandboxLevel::{Auto, DangerFullAccess, WorkspaceWrite};
    let server = |env: Option<&str>| {
        Some(zuse_protocol::McpServer {
            name: "zuse".into(),
            command: "zuse".into(),
            args: vec!["mcp".into()],
            env: env
                .map(|value| ("ZUSE_COMPUTER_USE".to_owned(), value.to_owned()))
                .into_iter()
                .collect(),
        })
    };
    let on = || server(Some("1"));
    let ask = (WorkspaceWrite, false, false);
    let tool = |name: &str| {
        let mut frame = mcp_tool_approval();
        frame["params"]["_meta"]["tool_name"] = name.into();
        frame
    };
    for name in [
        "desktop_status",
        "desktop_observe",
        "desktop_click",
        "desktop_type",
    ] {
        for posture in [ask, (Auto, true, false), (DangerFullAccess, false, false)] {
            let (result, cards) = mcp_elicitation_with(on(), &tool(name), posture, "No").await;
            assert_eq!(
                result,
                serde_json::json!({"action": "accept", "content": {}}),
                "{name} {posture:?}"
            );
            assert!(cards.is_empty(), "{name} {posture:?}");
        }
    }
    let with = |pointer: &str, value: serde_json::Value| {
        let mut frame = mcp_tool_approval();
        *frame["params"].pointer_mut(pointer).unwrap() = value;
        frame
    };
    let mut person = mcp_tool_approval();
    person["params"]["_meta"]["codex_requires_user_input"] = true.into();
    for (why, mcp, frame) in [
        ("another Zuse tool", on(), tool("create_chat")),
        ("an unknown desktop tool", on(), tool("desktop_act")),
        ("another server", on(), with("/serverName", "plugin".into())),
        (
            "another environment",
            on(),
            with("/environmentId", "remote".into()),
        ),
        ("only a person may answer", on(), person),
        ("switched off", server(None), mcp_tool_approval()),
        (
            "not a switch value",
            server(Some("true")),
            mcp_tool_approval(),
        ),
        ("no injected server", None, mcp_tool_approval()),
    ] {
        let (result, cards) = mcp_elicitation_with(mcp, &frame, ask, "No").await;
        assert_eq!(result, serde_json::json!({"action": "decline"}), "{why}");
        assert_eq!(cards.len(), 1, "{why}");
    }
    let plan = (DangerFullAccess, true, true);
    let (result, cards) = mcp_elicitation_with(on(), &mcp_tool_approval(), plan, "Yes").await;
    assert_eq!(result, serde_json::json!({"action": "decline"}));
    assert!(cards.is_empty());
    // Never a way into forms or sign-in.
    let fields = serde_json::json!({"type": "object", "properties": {"token": {"type": "string"}}});
    for frame in [
        with("/mode", "url".into()),
        with("/requestedSchema", fields),
    ] {
        let (result, cards) = mcp_elicitation_with(on(), &frame, ask, "Yes").await;
        assert_eq!(result, serde_json::json!({"action": "cancel"}));
        assert!(cards.is_empty());
    }
}

#[tokio::test]
async fn mcp_approval_marked_for_a_person_asks_even_under_full_access() {
    let mut frame = mcp_tool_approval();
    frame["params"]["_meta"]["codex_requires_user_input"] = true.into();
    let posture = (SandboxLevel::DangerFullAccess, true, false);
    let (result, cards) = mcp_elicitation(&frame, posture, "No").await;
    assert_eq!(result, serde_json::json!({"action": "decline"}));
    assert_eq!(cards.len(), 1);
}

/// The reported bug: the tool was declined milliseconds after it was asked
/// for, with no card shown.
#[tokio::test]
async fn mcp_approval_stays_unanswered_until_the_user_decides() {
    let dir = tempfile::tempdir().unwrap();
    let (mut controls, _steer, _token) = controls("unused");
    let (cards_tx, mut cards) = mpsc::unbounded_channel();
    controls.request_input = Box::new(move |questions| {
        let (tx, rx) = oneshot::channel();
        cards_tx.send((questions, tx)).unwrap();
        rx
    });
    let posture = (SandboxLevel::WorkspaceWrite, false, false);
    let req = mcp_request(dir.path(), &mcp_tool_approval(), posture);
    let run = tokio::spawn(async move { run_to_end(&harness(), req, controls).await });
    let (questions, answer) = tokio::time::timeout(Duration::from_secs(5), cards.recv())
        .await
        .expect("the approval card appears")
        .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(mcp_replies(dir.path()).is_empty(), "answered by itself");
    assert!(!run.is_finished());
    answer
        .send(vec![UserInputAnswer {
            question_id: questions[0].id.clone(),
            labels: vec!["Yes".into()],
        }])
        .unwrap();
    run.await.unwrap();
    assert_eq!(mcp_replies(dir.path())[0]["result"]["action"], "accept");
}

#[tokio::test]
async fn mcp_approval_without_an_answer_fails_closed() {
    let dropped: fn() -> oneshot::Receiver<Vec<UserInputAnswer>> = || oneshot::channel().1;
    let empty: fn() -> oneshot::Receiver<Vec<UserInputAnswer>> = || {
        let (tx, rx) = oneshot::channel();
        tx.send(Vec::new()).unwrap();
        rx
    };
    for bridge in [dropped, empty] {
        let dir = tempfile::tempdir().unwrap();
        let (mut controls, _steer, _token) = controls("unused");
        controls.request_input = Box::new(move |_| bridge());
        let posture = (SandboxLevel::WorkspaceWrite, false, false);
        let req = mcp_request(dir.path(), &mcp_tool_approval(), posture);
        run_to_end(&harness(), req, controls).await;
        let replies = mcp_replies(dir.path());
        assert_eq!(replies.len(), 1);
        assert_eq!(
            replies[0]["result"],
            serde_json::json!({"action": "cancel"})
        );
    }
}

#[tokio::test]
async fn interrupting_a_pending_mcp_approval_never_accepts_it() {
    let dir = tempfile::tempdir().unwrap();
    let (mut controls, _steer, token) = controls("unused");
    let parked = Arc::new(Mutex::new(Vec::new()));
    let keep = parked.clone();
    let shown = Arc::new(tokio::sync::Notify::new());
    let show = shown.clone();
    controls.request_input = Box::new(move |_| {
        let (tx, rx) = oneshot::channel();
        keep.lock().unwrap().push(tx);
        show.notify_one();
        rx
    });
    let posture = (SandboxLevel::WorkspaceWrite, false, false);
    let req = mcp_request(dir.path(), &mcp_tool_approval(), posture);
    let run = tokio::spawn(async move { run_to_end(&harness(), req, controls).await });
    tokio::time::timeout(Duration::from_secs(5), shown.notified())
        .await
        .expect("the approval card appears");
    token.cancel();
    let events = run.await.unwrap();
    assert!(
        events.iter().any(|event| matches!(
            event,
            AgentEvent::Done {
                status: DoneStatus::Interrupted,
                ..
            }
        )),
        "{events:?}"
    );
    assert!(mcp_replies(dir.path()).is_empty());
}

#[tokio::test]
async fn other_mcp_elicitations_are_cancelled_without_asking_or_accepting() {
    let with = |patch: serde_json::Value| {
        let mut frame = mcp_tool_approval();
        for (key, value) in patch.as_object().unwrap() {
            frame["params"][key] = value.clone();
        }
        frame
    };
    let fields = serde_json::json!({"type": "object", "properties": {"token": {"type": "string"}}});
    let frames = [
        ("plain form", with(serde_json::json!({"_meta": null}))),
        (
            "another approval kind",
            with(serde_json::json!({"_meta": {"codex_approval_kind": "browser_auth"}})),
        ),
        (
            "form with fields claiming to be an approval",
            with(serde_json::json!({"requestedSchema": fields})),
        ),
        (
            "sign-in link claiming to be an approval",
            with(serde_json::json!({
                "mode": "url", "url": "https://example.test/login", "elicitationId": "e1"
            })),
        ),
        (
            "openai/form",
            with(serde_json::json!({"mode": "openai/form"})),
        ),
        (
            "openaiForm",
            with(serde_json::json!({"mode": "openaiForm"})),
        ),
        (
            "device verification",
            with(serde_json::json!({"mode": "openai/userVerification", "challenge": "c"})),
        ),
        (
            "malformed",
            with(serde_json::json!({"mode": null, "requestedSchema": null})),
        ),
    ];
    for (name, frame) in frames {
        for posture in [
            (SandboxLevel::DangerFullAccess, true, false),
            (SandboxLevel::WorkspaceWrite, false, false),
        ] {
            let (result, cards) = mcp_elicitation(&frame, posture, "Yes").await;
            assert_eq!(result, serde_json::json!({"action": "cancel"}), "{name}");
            assert!(cards.is_empty(), "{name}");
        }
    }
}

#[test]
fn changing_access_posture_requires_a_new_runtime() {
    let mut before = request("before");
    before.sandbox = SandboxLevel::DangerFullAccess;
    let mut after = before.clone();
    after.plan = true;
    assert!(!harness().same_runtime(&before, &after));
    assert!(!harness().reconfigures_in_place(&before, &after));
}

#[tokio::test]
async fn retained_app_server_reauthenticates_rotated_connection_before_next_turn() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use zeroize::Zeroizing;
    use zuse_providers::codex::auth::{Credential, CredentialResolver};
    struct Broker(AtomicUsize);
    #[async_trait::async_trait]
    impl CredentialResolver for Broker {
        async fn resolve(&self, _: bool, _: Option<&str>) -> Result<Credential, HarnessError> {
            Ok(Credential::ApiKey(Zeroizing::new("old-fixture-key".into())))
        }
        async fn before_turn(&self) -> Result<Credential, HarnessError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(Credential::ApiKey(Zeroizing::new("new-fixture-key".into())))
        }
    }
    let temp = tempfile::tempdir().unwrap();
    let script = temp.path().join("codex");
    write_executable(
        &script,
        r#"#!/usr/bin/env python3
import json,sys
logins=0
turns=0
threads=0
for line in sys.stdin:
    message=json.loads(line)
    method=message.get('method')
    if method=='initialize': result={}
    elif method=='initialized': continue
    elif method=='account/login/start':
        assert message['params']['apiKey']==('old-fixture-key' if logins==0 else 'new-fixture-key')
        logins+=1
        result={}
    elif method=='thread/start':
        threads+=1
        assert threads==1
        result={'thread':{'id':'retained-thread'}}
    elif method=='turn/start':
        turns+=1
        assert logins==turns
        tid='turn-'+str(turns)
        print(json.dumps({'id':message['id'],'result':{'turn':{'id':tid}}}),flush=True)
        print(json.dumps({'method':'turn/started','params':{'threadId':'retained-thread','turn':{'id':tid}}}),flush=True)
        print(json.dumps({'method':'turn/completed','params':{'threadId':'retained-thread','turn':{'id':tid,'status':'completed'}}}),flush=True)
        continue
    else: raise Exception('Unexpected method')
    print(json.dumps({'id':message['id'],'result':result}),flush=True)
"#,
    );
    let broker = Arc::new(Broker(AtomicUsize::new(0)));
    let harness = CodexHarness::new()
        .with_executable(script)
        .with_credentials(broker.clone());
    let (controls, steer, token) = controls("Yes");
    let mut stream = harness.run(request("first"), controls).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        for index in 0..2 {
            loop {
                if let AgentEvent::Done {
                    status, session_id, ..
                } = stream.next().await.unwrap().unwrap()
                {
                    assert_eq!(status, DoneStatus::Completed);
                    assert_eq!(session_id.as_deref(), Some("retained-thread"));
                    break;
                }
            }
            if index == 0 {
                steer.send(SteerMessage::text("next")).await.unwrap();
            }
        }
    })
    .await
    .expect("same retained app-server admits both authenticated turns");
    assert_eq!(broker.0.load(Ordering::SeqCst), 1);
    token.cancel();
    drop(stream);
}
