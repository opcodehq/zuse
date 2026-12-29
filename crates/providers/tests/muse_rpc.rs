//! Muse Code driver against a fake `muse serve` speaking the session protocol.
#![cfg(unix)]
use futures::StreamExt;
use serde_json::Value;
use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};
use zuse_protocol::{
    AgentEvent, DoneStatus, ReasoningLevel, RunRequest, SandboxLevel, UserInputAnswer,
    UserInputQuestion,
};
use zuse_providers::{
    CancellationToken, Harness, MuseHarness, RunControls, SteerMessage, TurnControl,
};

const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/fake-muse.py");

/// A launcher for the fixture with `env` set (never this process's env).
fn launcher(dir: &Path, env: &str) -> PathBuf {
    std::fs::set_permissions(FIXTURE, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = dir.join("muse");
    std::fs::write(
        &path,
        // The fixture logs into its working directory; keep probes (which
        // run in this process's directory) inside the test's own.
        format!(
            "#!/bin/sh\ncd '{}' || exit 1\n{env} exec python3 '{FIXTURE}' \"$@\"\n",
            dir.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn harness(dir: &Path, env: &str) -> MuseHarness {
    MuseHarness::new()
        .with_executable(launcher(dir, env))
        .with_graces(Duration::from_millis(500), Duration::from_millis(200))
}

fn request(cwd: &Path, prompt: &str) -> RunRequest {
    RunRequest {
        plan: false,
        prompt: prompt.into(),
        harness: None,
        model: None,
        reasoning: None,
        model_options: Default::default(),
        cwd: cwd.display().to_string(),
        sandbox: SandboxLevel::WorkspaceWrite,
        auto_approve: false,
        resume: None,
        attachments: vec![],
        worktree: None,
        mcp: None,
    }
}

type Asked = Arc<Mutex<Vec<UserInputQuestion>>>;

/// Controls whose input bridge answers every question with `answer`.
fn controls(
    answer: &'static str,
) -> (
    RunControls,
    mpsc::Sender<SteerMessage>,
    CancellationToken,
    TurnControl,
    Asked,
) {
    let (tx, rx) = mpsc::channel(8);
    let token = CancellationToken::new();
    let turn = TurnControl::default();
    let asked: Asked = Default::default();
    let seen = asked.clone();
    (
        RunControls {
            realtime: None,
            execution_lease: None,
            steering: rx,
            interrupt: token.clone(),
            request_input: Box::new(move |questions: Vec<UserInputQuestion>| {
                let answers = questions
                    .iter()
                    .map(|q| UserInputAnswer {
                        question_id: q.id.clone(),
                        labels: vec![answer.into()],
                        attachments: Vec::new(),
                    })
                    .collect();
                seen.lock().unwrap().extend(questions);
                let (tx, rx) = oneshot::channel();
                let _ = tx.send(answers);
                rx
            }),
            turn: turn.clone(),
        },
        tx,
        token,
        turn,
        asked,
    )
}

async fn collect(
    harness: &MuseHarness,
    request: RunRequest,
    answer: &'static str,
) -> Vec<AgentEvent> {
    let (controls, tx, _, _, _) = controls(answer);
    drop(tx);
    let stream = harness.run(request, controls).await.unwrap();
    tokio::time::timeout(
        Duration::from_secs(10),
        stream.map(Result::unwrap).collect(),
    )
    .await
    .expect("stream ends")
}

fn text(events: &[AgentEvent]) -> String {
    events
        .iter()
        .filter_map(|e| match e {
            AgentEvent::TextDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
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

fn wire(dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(dir.join("commands.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn sent<'a>(wire: &'a [Value], method: &str) -> Vec<&'a Value> {
    wire.iter().filter(|f| f["method"] == method).collect()
}

#[tokio::test]
async fn a_streamed_turn_carries_text_usage_context_and_the_session_contract() {
    let dir = tempfile::tempdir().unwrap();
    let mut req = request(dir.path(), "hello");
    req.reasoning = Some(ReasoningLevel::High);
    req.model = Some("muse-test".into());
    let events = collect(&harness(dir.path(), ""), req, "Yes").await;
    assert!(matches!(
        &events[0],
        AgentEvent::SessionStarted { session_id, model, .. }
            if session_id == "native-muse-session" && model == "muse-test"
    ));
    assert_eq!(text(&events), "Hello 🌍");
    assert!(events.contains(&AgentEvent::Usage {
        input_tokens: 12,
        output_tokens: 3
    }));
    assert!(events.contains(&AgentEvent::ContextUsage {
        tokens: Some(15),
        window: Some(1000)
    }));
    assert_eq!(dones(&events), [(DoneStatus::Completed, None)]);

    let wire = wire(dir.path());
    let init = sent(&wire, "initialize")[0];
    assert_eq!(
        init["params"]["capabilities"]["requestedCapabilities"],
        serde_json::json!(["sessionMcp"])
    );
    assert!(sent(&wire, "initialized").len() == 1);
    let start = &sent(&wire, "session/start")[0]["params"];
    assert_eq!(start["permissionProfile"], ":ask-me");
    assert_eq!(start["approvalMode"], "promptUnmatched");
    assert_eq!(start["providerId"], "meta");
    assert_eq!(start["modelId"], "muse-test");
    assert!(start["commandId"].as_str().is_some_and(|id| id.len() == 36));
    let turn = &sent(&wire, "turn/start")[0]["params"];
    assert_eq!(turn["reasoningEffort"], "high");
    assert_eq!(turn["input"][0]["text"], "hello");
    assert_eq!(turn["sessionId"], "native-muse-session");
    let root = dir.path().canonicalize().unwrap().display().to_string();
    assert_eq!(turn["workspaceRoots"], serde_json::json!([root]));
    assert_ne!(turn["commandId"], start["commandId"]);
}

#[tokio::test]
async fn a_question_takes_files_and_muse_reads_where_they_are() {
    let dir = tempfile::tempdir().unwrap();
    let (mut controls, tx, _, _, _) = controls("unused");
    drop(tx);
    controls.request_input = Box::new(|asked| {
        assert!(asked[0].takes_files);
        let answer = UserInputAnswer {
            question_id: asked[0].id.clone(),
            labels: vec!["One".into()],
            attachments: vec!["/up/sketch.png".into()],
        };
        let (tx, rx) = oneshot::channel();
        let _ = tx.send(zuse_protocol::answer_files::for_agent(&asked, &[answer]));
        rx
    });
    let muse = harness(dir.path(), "");
    let stream = muse
        .run(request(dir.path(), "question"), controls)
        .await
        .unwrap();
    let events: Vec<_> = tokio::time::timeout(Duration::from_secs(10), stream.collect())
        .await
        .expect("stream ends");
    assert!(!events.is_empty());
    let wire = wire(dir.path());
    let reply = &sent(&wire, "userInput/answer")[0]["params"]["answers"][0];
    let said = reply["freeText"].as_str().unwrap();
    assert!(said.starts_with("One\n") && said.ends_with("- /up/sketch.png"));
}
