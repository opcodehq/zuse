use super::host::lock;
use super::*;
use futures::StreamExt;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Notify, mpsc, oneshot};
use zuse_harness::{Call, Message, Role, Usage};
use zuse_protocol::{DoneStatus, McpServer, SandboxLevel, SessionStatus, UserInputAnswer};
use zuse_providers::{SteerMessage, TurnControl};
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Seen {
    root: String,
    agent: String,
    model: String,
    reasoning: Option<String>,
    tools: Vec<String>,
    purpose: RequestPurpose,
    messages: zuse_harness::Messages,
}
struct ModelFixture {
    replies: Mutex<VecDeque<ModelOutput>>,
    seen: Mutex<Vec<Seen>>,
    block_root: AtomicBool,
    block_child: AtomicBool,
    /// So many of the next root requests stall.
    stalls: std::sync::atomic::AtomicUsize,
    blocked: Notify,
    release: Notify,
    removed: Notify,
}
fn output(text: &str, calls: Vec<Call>) -> ModelOutput {
    let mut parts = vec![json!({"type":"text","text":text})];
    parts.extend(calls.iter().map(|call| json!({"type":"tool-call","toolCallId":call.id,"toolName":call.name,"input":call.input})));
    ModelOutput {
        messages: vec![Message {
            role: Role::Assistant,
            content: Value::Array(parts).into(),
            metadata: BTreeMap::new().into(),
        }],
        calls,
        text: text.into(),
        usage: Usage {
            input_tokens: 20,
            output_tokens: 5,
            ..Usage::default()
        },
    }
}
fn call(id: &str, name: &str, input: Value) -> Call {
    Call {
        id: id.into(),
        name: name.into(),
        input,
    }
}
impl ModelFixture {
    fn new(replies: Vec<ModelOutput>) -> Arc<Self> {
        Arc::new(Self {
            replies: Mutex::new(replies.into()),
            seen: Mutex::new(vec![]),
            block_root: AtomicBool::new(false),
            block_child: AtomicBool::new(false),
            stalls: Default::default(),
            blocked: Notify::new(),
            release: Notify::new(),
            removed: Notify::new(),
        })
    }
}
#[async_trait]
impl Models for ModelFixture {
    async fn inventory(&self, _: bool, _: &CancellationToken) -> Result<Vec<HarnessModel>, Error> {
        Ok(["chatgpt/fixture", "chatgpt/next"]
            .into_iter()
            .map(|id| HarnessModel {
                description: None,
                reasoning_levels: None,
                id: id.into(),
                label: id.into(),
                context_window_tokens: Some(100000),
                auto_compact_token_limit: None,
                effective_context_window_percent: Some(95.5),
                unlimited: false,
            })
            .collect())
    }
    async fn request(&self, input: ModelInput) -> Result<ModelOutput, Error> {
        let child = input.root_id != input.agent_id;
        lock(&self.seen).push(Seen {
            root: input.root_id.clone(),
            agent: input.agent_id.clone(),
            model: input.model.clone(),
            reasoning: input.reasoning.clone(),
            tools: input.tools.keys().cloned().collect(),
            purpose: input.purpose,
            messages: input.messages.to_vec(),
        });
        if self.block_root.load(Ordering::Acquire) && !child
            || self.block_child.load(Ordering::Acquire) && child
        {
            (input.text)("working".into());
            self.blocked.notify_one();
            self.release.notified().await;
        }
        let stalls = |n: usize| n.checked_sub(1);
        if !child
            && self
                .stalls
                .try_update(Ordering::AcqRel, Ordering::Acquire, stalls)
                .is_ok()
        {
            return Err(Error::Model {
                code: "managed_inference_model_stalled".into(),
                status: None,
            });
        }
        let output = if child {
            output("child completed", vec![])
        } else {
            lock(&self.replies)
                .pop_front()
                .unwrap_or_else(|| output("continued", vec![]))
        };
        (input.text)(output.text.clone());
        Ok(output)
    }
    fn remove_root(&self, _: &str) {
        self.removed.notify_one();
    }
}
fn harness(root: &std::path::Path, fixture: Arc<ModelFixture>) -> NativeHarness {
    NativeHarness {
        scheduling: Default::default(),
        extensions: zuse_harness_extensions::Registry::load(&root.join("profile")).unwrap(),
        profile: root.join("profile"),
        device_id: "device".into(),
        models: fixture,
        command_host: std::env::current_exe().unwrap(),
        uploads: crate::Uploads::from_root(&root.join("uploads")),
        interns: None,
    }
}
fn request(root: &std::path::Path) -> RunRequest {
    RunRequest {
        plan: false,
        prompt: "Implement this".into(),
        harness: Some(HarnessId::Zuse),
        model: Some("chatgpt/fixture".into()),
        reasoning: None,
        model_options: Default::default(),
        cwd: root.to_string_lossy().into_owned(),
        sandbox: SandboxLevel::WorkspaceWrite,
        auto_approve: false,
        resume: None,
        attachments: vec![],
        worktree: None,
        mcp: None,
    }
}
fn run_controls() -> (
    RunControls,
    mpsc::Sender<SteerMessage>,
    Arc<Mutex<Vec<zuse_protocol::UserInputQuestion>>>,
) {
    let (tx, rx) = mpsc::channel(32);
    let questions = Arc::new(Mutex::new(vec![]));
    let captured = questions.clone();
    (
        RunControls {
            realtime: None,
            execution_lease: None,
            request_input: Box::new(move |questions| {
                lock(&captured).extend(questions.clone());
                let (tx, rx) = oneshot::channel();
                let _ = tx.send(
                    questions
                        .into_iter()
                        .map(|q| zuse_protocol::UserInputAnswer {
                            question_id: q.id,
                            labels: vec!["Allow once".into()],
                            attachments: Vec::new(),
                        })
                        .collect(),
                );
                rx
            }),
            steering: rx,
            interrupt: CancellationToken::new(),
            turn: TurnControl::default(),
        },
        tx,
        questions,
    )
}
async fn turn(
    stream: &mut BoxStream<'static, Result<AgentEvent, HarnessError>>,
) -> Vec<AgentEvent> {
    tokio::time::timeout(Duration::from_secs(5), async {
        let mut events = vec![];
        loop {
            let event = stream
                .next()
                .await
                .expect("session stream ended")
                .expect("session failed");
            let done = matches!(event, AgentEvent::Done { .. });
            events.push(event);
            if done {
                return events;
            }
        }
    })
    .await
    .unwrap()
}
async fn retired(fixture: &ModelFixture) {
    tokio::time::timeout(Duration::from_secs(5), fixture.removed.notified())
        .await
        .unwrap();
}
#[tokio::test]
async fn native_uploaded_image_snapshots_are_readable_initially_and_after_steering() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    let root = tempfile::tempdir().unwrap();
    let uploads = tempfile::tempdir().unwrap();
    let initial = uploads.path().join("initial.png");
    let followup = uploads.path().join("followup.png");
    let initial_bytes = b"\x89PNG\r\n\x1a\ninitial";
    let followup_bytes = b"\x89PNG\r\n\x1a\nfollowup";
    std::fs::write(&initial, initial_bytes).unwrap();
    std::fs::write(&followup, followup_bytes).unwrap();
    let fixture = ModelFixture::new(vec![
        output(
            "read initial",
            vec![call("initial-image", "read_image", json!({"path":initial}))],
        ),
        output("initial done", vec![]),
    ]);
    let harness = harness(root.path(), fixture.clone());
    let mut request = request(root.path());
    request.attachments = vec![initial.to_string_lossy().into_owned()];
    let (controls, steering, _) = run_controls();
    let interrupt = controls.interrupt.clone();
    let mut stream = harness.run(request.clone(), controls).await.unwrap();
    // Registration is complete before run returns. The reader must return
    // the original snapshot even if the upload is replaced before its call.
    std::fs::write(&initial, b"replacement, not authorized").unwrap();
    let events = turn(&mut stream).await;
    let session = events
        .iter()
        .find_map(|event| match event {
            AgentEvent::SessionStarted { session_id, .. } => Some(session_id.clone()),
            _ => None,
        })
        .unwrap();
    lock(&fixture.replies).extend([
        output(
            "read followup",
            vec![call(
                "followup-image",
                "read_image",
                json!({"path":followup}),
            )],
        ),
        output("followup done", vec![]),
    ]);
    steering
        .send(SteerMessage {
            prompt: "Read this followup image".into(),
            message_id: Some("image-followup".into()),
            attachments: vec![followup.to_string_lossy().into_owned()],
            config: None,
        })
        .await
        .unwrap();
    turn(&mut stream).await;
    let seen = lock(&fixture.seen);
    for (call_id, bytes) in [
        ("initial-image", initial_bytes.as_slice()),
        ("followup-image", followup_bytes.as_slice()),
    ] {
        let result = seen
            .iter()
            .flat_map(|input| input.messages.iter())
            .filter_map(|message| message.content.as_array())
            .flatten()
            .find(|part| part["type"] == "tool-result" && part["toolCallId"] == call_id)
            .unwrap_or_else(|| panic!("missing tool result for {call_id}"));
        assert_eq!(result["output"]["type"], "content");
        assert_eq!(result["output"]["value"][0]["mediaType"], "image/png");
        assert_eq!(
            result["output"]["value"][0]["data"]["data"],
            STANDARD.encode(bytes)
        );
    }
    drop(seen);
    interrupt.cancel();
    while stream.next().await.is_some() {}
    retired(&fixture).await;
    drop(stream);
    // Restart without reattaching either file, and remove the source upload.
    // The new runtime must recover only the persisted admitted snapshots.
    std::fs::remove_file(&followup).unwrap();
    lock(&fixture.replies).extend([
        output(
            "read saved upload",
            vec![call(
                "restored-image",
                "read_image",
                json!({"path":followup}),
            )],
        ),
        output("restored done", vec![]),
    ]);
    request.resume = Some(session);
    request.attachments.clear();
    let (controls, _, _) = run_controls();
    let resumed_interrupt = controls.interrupt.clone();
    let mut resumed = harness.run(request, controls).await.unwrap();
    turn(&mut resumed).await;
    let seen = lock(&fixture.seen);
    let restored = seen
        .iter()
        .flat_map(|input| input.messages.iter())
        .filter_map(|message| message.content.as_array())
        .flatten()
        .find(|part| part["type"] == "tool-result" && part["toolCallId"] == "restored-image")
        .expect("restored upload tool result");
    assert_eq!(restored["output"]["type"], "content");
    assert_eq!(
        restored["output"]["value"][0]["data"]["data"],
        STANDARD.encode(followup_bytes)
    );
    drop(seen);
    resumed_interrupt.cancel();
    while resumed.next().await.is_some() {}
    retired(&fixture).await;
}

#[tokio::test]
async fn native_file_attachments_do_not_fail_the_turn_and_stay_readable() {
    let root = tempfile::tempdir().unwrap();
    let uploads = tempfile::tempdir().unwrap();
    let image = uploads.path().join("shot.png");
    let deck = uploads.path().join("deck.pdf");
    let notes = uploads.path().join("notes.txt");
    std::fs::write(&image, b"\x89PNG\r\n\x1a\nshot").unwrap();
    // No cross-reference table: readers recover the objects by scanning.
    std::fs::write(&deck, "%PDF-1.4\n1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 200] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>\nendobj\n4 0 obj\n<< /Length 43 >>\nstream\nBT /F1 20 Tf 20 150 Td (Deck contents) Tj ET\nendstream\nendobj\n5 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\ntrailer\n<< /Root 1 0 R >>\n").unwrap();
    std::fs::write(&notes, "followup notes").unwrap();
    let fixture = ModelFixture::new(vec![
        output(
            "read deck",
            vec![call("deck", "read_pdf", json!({"path":deck}))],
        ),
        output("deck done", vec![]),
    ]);
    let harness = harness(root.path(), fixture.clone());
    let mut request = request(root.path());
    request.attachments = [&deck, &image]
        .map(|path| path.to_string_lossy().into_owned())
        .into();
    let (controls, steering, _) = run_controls();
    let interrupt = controls.interrupt.clone();
    let mut stream = harness.run(request.clone(), controls).await.unwrap();
    let events = turn(&mut stream).await;
    let session = events
        .iter()
        .find_map(|event| match event {
            AgentEvent::SessionStarted { session_id, .. } => Some(session_id.clone()),
            _ => None,
        })
        .unwrap();
    lock(&fixture.replies).extend([
        output(
            "read notes",
            vec![call("notes", "read_file", json!({"path":notes}))],
        ),
        output("notes done", vec![]),
    ]);
    steering
        .send(SteerMessage {
            prompt: "Read these notes".into(),
            message_id: Some("file-followup".into()),
            attachments: vec![notes.to_string_lossy().into_owned()],
            config: None,
        })
        .await
        .unwrap();
    turn(&mut stream).await;
    interrupt.cancel();
    while stream.next().await.is_some() {}
    retired(&fixture).await;
    drop(stream);
    // A restarted conversation keeps the document after its upload is gone.
    std::fs::remove_file(&deck).unwrap();
    lock(&fixture.replies).extend([
        output(
            "read saved deck",
            vec![call("restored", "read_pdf", json!({"path":deck}))],
        ),
        output("restored done", vec![]),
    ]);
    request.resume = Some(session);
    request.attachments.clear();
    let (controls, _, _) = run_controls();
    let interrupt = controls.interrupt.clone();
    let mut resumed = harness.run(request, controls).await.unwrap();
    turn(&mut resumed).await;
    let seen = lock(&fixture.seen);
    let parts = || {
        seen.iter()
            .flat_map(|input| input.messages.iter())
            .filter_map(|message| message.content.as_array())
            .flatten()
    };
    for (call_id, expected) in [
        ("deck", "Deck contents"),
        ("notes", "followup notes"),
        ("restored", "Deck contents"),
    ] {
        let result = parts()
            .find(|part| part["type"] == "tool-result" && part["toolCallId"] == call_id)
            .unwrap_or_else(|| panic!("missing tool result for {call_id}"));
        assert!(
            result["output"]["value"]
                .as_str()
                .unwrap()
                .contains(expected),
            "{result}"
        );
    }
    // Only the real image is sent inline.
    assert!(
        parts()
            .filter(|part| part["type"] == "image")
            .all(|part| part["mediaType"] == "image/png")
    );
    assert!(parts().any(|part| part["type"] == "image"));
    drop(seen);
    interrupt.cancel();
    while resumed.next().await.is_some() {}
    retired(&fixture).await;
}

#[tokio::test]
async fn native_session_streams_real_file_tools_children_attachments_steering_and_resume() {
    use sha2::{Digest, Sha256};
    let root = tempfile::tempdir().unwrap();
    std::fs::write(root.path().join("seed.txt"), "before").unwrap();
    let hash = format!("{:x}", Sha256::digest(b"before"));
    let fixture = ModelFixture::new(vec![
        output(
            "inspect",
            vec![call("read", "read_file", json!({"path":"seed.txt"}))],
        ),
        output(
            "edit",
            vec![call(
                "write",
                "write_file",
                json!({"path":"seed.txt","content":"after","expected_hash":hash}),
            )],
        ),
        output(
            "delegate",
            vec![
                call(
                    "spawn-a",
                    "spawn_agent",
                    json!({"name":"a","message":"Inspect A","inherit":false}),
                ),
                call(
                    "spawn-b",
                    "spawn_agent",
                    json!({"name":"b","message":"Inspect B","inherit":false}),
                ),
            ],
        ),
        output("wait", vec![]),
        output("finished", vec![]),
    ]);
    let harness = harness(root.path(), fixture.clone());
    let mut request = request(root.path());
    let image = root.path().join("image.png");
    std::fs::write(&image, b"\x89PNG\r\n\x1a\nfixture").unwrap();
    request
        .attachments
        .push(image.to_string_lossy().into_owned());
    request.mcp = Some(McpServer {
        name: "zuse".into(),
        env: [
            ("ZUSE_IPC_PORT".into(), "9".into()),
            ("ZUSE_CHAT_ID".into(), "parent-chat".into()),
            ("ZUSE_DEVICE_ID".into(), "device".into()),
        ]
        .into_iter()
        .collect(),
        ..Default::default()
    });
    let (controls, steering, questions) = run_controls();
    let interrupt = controls.interrupt.clone();
    let mut stream = harness.run(request.clone(), controls).await.unwrap();
    let events = turn(&mut stream).await;
    assert_eq!(
        std::fs::read_to_string(root.path().join("seed.txt")).unwrap(),
        "after"
    );
    assert_eq!(lock(&questions).len(), 1);
    assert!(lock(&questions)[0].question.contains("write_file"));
    let session = events
        .iter()
        .find_map(|event| {
            if let AgentEvent::SessionStarted {
                harness: HarnessId::Zuse,
                session_id,
                ..
            } = event
            {
                Some(session_id.clone())
            } else {
                None
            }
        })
        .unwrap();
    assert!(events.iter().any(|event| matches!(
        event,
        AgentEvent::ToolCall {
            call: zuse_protocol::ToolCall::WriteFile { .. },
            ..
        }
    )));
    assert!(
        events
            .iter()
            .any(|event| matches!(event, AgentEvent::AssistantMessageCompleted { .. }))
    );
    for spawn in ["spawn-a", "spawn-b"] {
        assert!(events.iter().any(|event| matches!(event, AgentEvent::Subagent { parent_tool_use_id, event } if parent_tool_use_id == spawn && matches!(event.as_ref(), AgentEvent::SessionStarted { .. }))), "missing {spawn}: {events:?}");
        assert!(events.iter().any(|event| matches!(event, AgentEvent::Subagent { parent_tool_use_id, event } if parent_tool_use_id == spawn && matches!(event.as_ref(), AgentEvent::Done { status: DoneStatus::Completed, .. }))));
    }
    let seen = lock(&fixture.seen).clone();
    assert!(
        seen.iter()
            .all(|input| input.tools.contains(&"zuse_plugins_call".into()))
    );
    assert!(seen.iter().any(|input| input.root != input.agent));
    assert!(
        seen[0]
            .messages
            .iter()
            .any(
                |message| message.content.as_array().is_some_and(|parts| parts
                    .iter()
                    .any(|part| part["type"] == "image" && part["mediaType"] == "image/png"))
            )
    );
    steering
        .send(SteerMessage {
            prompt: "Next constraint".into(),
            message_id: Some("delivery".into()),
            attachments: vec![],
            config: None,
        })
        .await
        .unwrap();
    let next = turn(&mut stream).await;
    assert_eq!(
        next.iter()
            .filter(|event| matches!(event, AgentEvent::Steered { .. }))
            .count(),
        1
    );
    interrupt.cancel();
    assert!(
        tokio::time::timeout(Duration::from_secs(5), stream.next())
            .await
            .unwrap()
            .is_none(),
        "retiring an idle runtime must not publish another turn completion"
    );
    drop(stream);
    retired(&fixture).await;
    request.resume = Some(session);
    request.attachments.clear();
    let (controls, _steering, _) = run_controls();
    let mut resumed = harness.run(request, controls).await.unwrap();
    assert!(matches!(
        turn(&mut resumed).await.last(),
        Some(AgentEvent::Done {
            status: DoneStatus::Completed,
            ..
        })
    ));
    assert!(
        lock(&fixture.seen)
            .last()
            .unwrap()
            .messages
            .iter()
            .any(|message| message.content == "Next constraint")
    );
    drop(resumed);
    retired(&fixture).await;
}
#[tokio::test]
async fn application_tools_retain_host_identity_and_read_only_policy() {
    let root = tempfile::tempdir().unwrap();
    let mut request = request(root.path());
    request.mcp = Some(McpServer {
        name: "zuse".into(),
        env: [
            ("ZUSE_IPC_PORT".into(), "9".into()),
            ("ZUSE_CHAT_ID".into(), "parent-chat".into()),
            ("ZUSE_DEVICE_ID".into(), "device".into()),
        ]
        .into_iter()
        .collect(),
        ..Default::default()
    });
    assert!(host::tools(&request, "other-device").is_err());
    let (mut controls, _, questions) = run_controls();
    let (tx, _) = mpsc::unbounded_channel();
    let app = host::Application {
        models: ModelFixture::new(vec![]),
        events: tx,
        stop: CancellationToken::new(),
        callbacks: host::callbacks(&mut controls),
        mode: Arc::new(Mutex::new(
            zuse_harness::native_tools::permission::RuntimeMode::FullAccess,
        )),
        tools: host::tools(&request, "device").unwrap(),
        cwd: root.path().into(),
        uploads: crate::Uploads::from_root(&root.path().join("uploads")),
    };
    use zuse_harness::Host;
    assert!(!app.tools().contains_key("zuse_intern_review_pr"));
    let context = zuse_harness::ToolContext {
        agent_id: "child".into(),
        call_id: "call".into(),
        cancel: CancellationToken::new(),
        permission_mode: zuse_harness::PermissionMode::Default,
        read_only: true,
    };
    let result = app
        .execute(
            "zuse_plugins_call",
            json!({"chatId":"override","address":"mail/send","arguments":{}}),
            context,
        )
        .await;
    assert!(matches!(result, Err(Error::Tool(message)) if message.contains("read-only")));
    assert!(lock(&questions).is_empty());
    let path = app.uploads.dir().join("notes.txt");
    std::fs::create_dir_all(app.uploads.dir()).unwrap();
    std::fs::write(&path, "uploaded notes").unwrap();
    let context = zuse_harness::ToolContext {
        agent_id: "child".into(),
        call_id: "upload".into(),
        cancel: CancellationToken::new(),
        permission_mode: zuse_harness::PermissionMode::Plan,
        read_only: true,
    };
    let result = app
        .execute("zuse_read_upload", json!({"path":path}), context.clone())
        .await
        .unwrap();
    assert!(
        matches!(result, zuse_harness::ToolOutput::Text(text) if text.contains("uploaded notes"))
    );
    std::fs::write(root.path().join("outside.txt"), "outside").unwrap();
    assert!(
        app.execute(
            "zuse_read_upload",
            json!({"path":root.path().join("outside.txt")}),
            context
        )
        .await
        .is_err()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_before_turn_admission_cannot_start_model_work_and_the_runtime_can_continue() {
    let root = tempfile::tempdir().unwrap();
    let fixture = ModelFixture::new(vec![]);
    let harness = harness(root.path(), fixture.clone());
    let (controls, steering, _) = run_controls();
    controls.turn.stop_turn();
    let mut stream = harness.run(request(root.path()), controls).await.unwrap();
    let stopped = turn(&mut stream).await;
    assert!(matches!(
        stopped.last(),
        Some(AgentEvent::Done {
            status: DoneStatus::Interrupted,
            ..
        })
    ));
    assert!(lock(&fixture.seen).is_empty());
    steering
        .send(SteerMessage::text("Continue deliberately"))
        .await
        .unwrap();
    let next = turn(&mut stream).await;
    assert!(matches!(
        next.last(),
        Some(AgentEvent::Done {
            status: DoneStatus::Completed,
            ..
        })
    ));
    drop(stream);
    retired(&fixture).await;
}

/// A computer whose server doesn't answer when it is asked for the sign-ins.
#[derive(Default)]
struct Unanswered(Notify);
impl Unanswered {
    fn models(self: &Arc<Self>) -> HarnessModels {
        let wire = zuse_harness::transport::NativeTransport::new().unwrap();
        let endpoints = [String::new(), String::new()];
        HarnessModels::configured(self.clone(), Arc::new(wire), endpoints).unwrap()
    }
    async fn asked(&self) {
        tokio::time::timeout(Duration::from_secs(10), self.0.notified())
            .await
            .expect("the agent asks for the sign-ins");
    }
}
#[async_trait]
impl crate::harness_models::Accounts for Unanswered {
    async fn before_turn(&self) -> Result<(), Error> {
        self.0.notify_one();
        std::future::pending().await
    }
    async fn list(&self) -> Result<Vec<crate::harness_models::Connection>, Error> {
        Ok(vec![])
    }
}
/// A Stop right after sending, with the agent of the last turn still there:
/// it checks the sign-ins for the new message and must hear the Stop
/// meanwhile, not when the server has answered.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_ends_a_message_that_waits_for_the_sign_ins() {
    let root = tempfile::tempdir().unwrap();
    let fixture = ModelFixture::new(vec![]);
    let models = Arc::new(Failing::new(fixture.clone()));
    let harness = NativeHarness {
        models: models.clone(),
        ..harness(root.path(), fixture.clone())
    };
    let (controls, steering, _) = run_controls();
    let stop = controls.interrupt.clone();
    let mut stream = harness.run(request(root.path()), controls).await.unwrap();
    turn(&mut stream).await;
    let accounts = Arc::new(Unanswered::default());
    *lock(&models.list) = Some(accounts.models());
    steering
        .send(SteerMessage {
            config: Some(Box::new(request(root.path()))),
            ..SteerMessage::text("stopped early")
        })
        .await
        .unwrap();
    accounts.asked().await;
    stop.cancel();
    tokio::time::timeout(Duration::from_secs(10), stream.collect::<Vec<_>>())
        .await
        .expect("the agent ends by itself");
    assert_eq!(lock(&fixture.seen).len(), 1, "the message never ran");
}

/// Whether the agent has the message and has not read it yet.
fn has_mail(root: &std::path::Path, fixture: &ModelFixture, message: &str) -> bool {
    use sha2::{Digest, Sha256};
    let agent = lock(&fixture.seen)[0].root.clone();
    let journal = root.join("profile").join("harness");
    let journal = journal.join(format!("{:x}", Sha256::digest(agent.as_bytes())));
    let state = zuse_harness::journal::JournalStore::inspect(&journal);
    let state = state.unwrap().unwrap();
    let mut mail = state.agents.iter().flat_map(|agent| &agent.mailbox);
    mail.any(|mail| mail.id == message)
}
/// A model that says `pieces` numbers, each on its own, before it goes on as
/// the fixture does. `at_once` leaves nobody a moment to read in between.
struct Talking {
    model: Arc<Failing>,
    pieces: usize,
    at_once: bool,
}
#[async_trait]
impl Models for Talking {
    async fn inventory(
        &self,
        refresh: bool,
        stop: &CancellationToken,
    ) -> Result<Vec<HarnessModel>, Error> {
        self.model.inventory(refresh, stop).await
    }
    async fn request(&self, input: ModelInput) -> Result<ModelOutput, Error> {
        for number in 0..self.pieces {
            (input.text)(format!("{number} "));
            if !self.at_once {
                tokio::task::yield_now().await;
            }
        }
        self.model.request(input).await
    }
    fn remove_root(&self, root: &str) {
        self.model.remove_root(root);
    }
}
fn talking(fixture: &Arc<ModelFixture>, pieces: usize, at_once: bool) -> Arc<Talking> {
    Arc::new(Talking {
        model: Arc::new(Failing::new(fixture.clone())),
        pieces,
        at_once,
    })
}
fn said(events: &[AgentEvent]) -> String {
    let text = |event: &AgentEvent| match event {
        AgentEvent::TextDelta { text } => Some(text.clone()),
        _ => None,
    };
    events.iter().filter_map(text).collect()
}
/// The agent writes faster than its words are read: the turn goes on, and
/// every word arrives.
#[tokio::test]
async fn a_slow_reader_ends_no_turn() {
    const PIECES: usize = 3000;
    let root = tempfile::tempdir().unwrap();
    let fixture = ModelFixture::new(vec![output("and done", vec![])]);
    let harness = NativeHarness {
        models: talking(&fixture, PIECES, true),
        ..harness(root.path(), fixture.clone())
    };
    let (controls, _steering, _) = run_controls();
    let mut stream = harness.run(request(root.path()), controls).await.unwrap();
    let events = turn(&mut stream).await;
    let end = events.last().unwrap();
    assert!(
        matches!(
            end,
            AgentEvent::Done {
                status: DoneStatus::Completed,
                ..
            }
        ),
        "{end:?}"
    );
    let all: String = (0..PIECES).map(|number| format!("{number} ")).collect();
    assert_eq!(said(&events), all + "and done");
}
/// Nobody reads while the agent is stopped: how the turn ended is still said
/// once somebody does.
#[tokio::test]
async fn a_slow_reader_still_hears_how_the_turn_ended() {
    let root = tempfile::tempdir().unwrap();
    let fixture = ModelFixture::new(vec![]);
    fixture.block_root.store(true, Ordering::Release);
    let harness = NativeHarness {
        models: talking(&fixture, 400, false),
        ..harness(root.path(), fixture.clone())
    };
    let (controls, _steering, _) = run_controls();
    let stop = controls.interrupt.clone();
    let stream = harness.run(request(root.path()), controls).await.unwrap();
    fixture.blocked.notified().await;
    for _ in 0..2000 {
        tokio::task::yield_now().await;
    }
    stop.cancel();
    retired(&fixture).await;
    let events = tokio::time::timeout(Duration::from_secs(10), stream.collect::<Vec<_>>())
        .await
        .expect("the agent ends by itself");
    let end = events.last().unwrap();
    assert!(
        matches!(
            end,
            Ok(AgentEvent::Done {
                status: DoneStatus::Interrupted,
                ..
            })
        ),
        "{end:?}"
    );
}
/// A message joins a turn while the server does not answer: the turn needs
/// nothing from it that it does not have, so it goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_joining_message_never_holds_up_the_turn() {
    let root = tempfile::tempdir().unwrap();
    let fixture = ModelFixture::new(vec![
        output("the first answer", vec![]),
        output("the second answer", vec![]),
    ]);
    fixture.block_root.store(true, Ordering::Release);
    let models = Arc::new(Failing::new(fixture.clone()));
    let harness = NativeHarness {
        models: models.clone(),
        ..harness(root.path(), fixture.clone())
    };
    let (controls, steering, _) = run_controls();
    let mut stream = harness.run(request(root.path()), controls).await.unwrap();
    fixture.blocked.notified().await;
    *lock(&models.list) = Some(Arc::new(Unanswered::default()).models());
    steering
        .send(SteerMessage {
            config: Some(Box::new(request(root.path()))),
            message_id: Some("joining".into()),
            ..SteerMessage::text("And this")
        })
        .await
        .unwrap();
    until("message handed over", || {
        has_mail(root.path(), &fixture, "joining")
    })
    .await;
    fixture.block_root.store(false, Ordering::Release);
    fixture.release.notify_one();
    let events = turn(&mut stream).await;
    let said = said(&events);
    assert!(said.contains("the first answer"), "{said}");
    assert!(said.contains("the second answer"), "{said}");
    let seen = lock(&fixture.seen);
    let last = serde_json::to_string(&seen.last().unwrap().messages).unwrap();
    assert!(last.contains("And this"), "{last}");
}

async fn doc_queue_stop_case(hard_stop: bool) {
    use sha2::{Digest, Sha256};
    use zuse_doc::SessionCommandPayload;
    let root = tempfile::tempdir().unwrap();
    let fixture = ModelFixture::new(vec![]);
    fixture.block_root.store(true, Ordering::Release);
    let mut native = harness(root.path(), fixture.clone());
    let profile = native.profile.clone();
    let registry = Arc::new(crate::HarnessRegistry::new());
    let core = crate::EngineCore::assemble_with_profile(
        crate::EngineProfile::local(&root.path().join("engine")).unwrap(),
        registry.clone(),
        HarnessId::Zuse,
        None,
    )
    .unwrap();
    native.device_id = core.device_id.clone();
    registry.register(Arc::new(native));
    core.workspace
        .create_chat(
            "chat",
            None,
            Some(&core.device_id),
            None,
            Some(root.path().to_string_lossy().into_owned()),
        )
        .unwrap();
    let mut request = request(root.path());
    request.auto_approve = true;
    request.sandbox = SandboxLevel::DangerFullAccess;
    core.doc_host
        .queue_command(
            "chat",
            SessionCommandPayload::Run {
                request: request.clone(),
                message_id: "first".into(),
            },
        )
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), fixture.blocked.notified())
        .await
        .unwrap();
    let id = core
        .doc_host
        .queue_message_with_behavior("chat", "cancelled constraint", vec![], true)
        .unwrap();
    assert!(core.doc_host.send_queued_now("chat", &id).await.unwrap());
    let root_id = lock(&fixture.seen)[0].root.clone();
    let journal = profile
        .join("harness")
        .join(format!("{:x}", Sha256::digest(root_id.as_bytes())));
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let state = zuse_harness::journal::JournalStore::inspect(&journal)
                .unwrap()
                .unwrap();
            if state
                .agents
                .iter()
                .any(|agent| agent.mailbox.iter().any(|mail| mail.id == id))
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(if hard_stop {
        core.sessions.interrupt("chat").await.unwrap()
    } else {
        core.sessions.settle_retained_turns().await.is_ok()
    });
    let state = zuse_harness::journal::JournalStore::inspect(&journal)
        .unwrap()
        .unwrap();
    assert!(
        state
            .agents
            .iter()
            .all(|agent| agent.mailbox.iter().all(|mail| mail.id != id))
    );
    fixture.block_root.store(false, Ordering::Release);
    let mut again = request.clone();
    request.prompt = "deliberate continuation".into();
    core.doc_host
        .queue_command(
            "chat",
            SessionCommandPayload::Run {
                request,
                message_id: "second".into(),
            },
        )
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if lock(&fixture.seen).len() >= 2
                && core
                    .sessions
                    .session_status("chat")
                    .is_some_and(|s| s.status == zuse_protocol::SessionStatus::Idle)
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    {
        let seen = lock(&fixture.seen);
        let last = seen.last().unwrap();
        assert_eq!(last.root, root_id);
        let messages = serde_json::to_string(&last.messages).unwrap();
        assert!(messages.contains("deliberate continuation"));
        assert!(!messages.contains("cancelled constraint"));
    }
    again.prompt = "cancelled constraint".into();
    core.doc_host
        .queue_command(
            "chat",
            SessionCommandPayload::Run {
                request: again,
                message_id: id.clone(),
            },
        )
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !lock(&fixture.seen).last().is_some_and(|seen| {
            let messages = serde_json::to_string(&seen.messages).unwrap();
            messages.contains("cancelled constraint")
        }) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the message sent again reaches the model");
    core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn doc_queue_steering_and_stop_share_the_native_durable_delivery_boundary() {
    doc_queue_stop_case(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_a_stop_dropped_unread_runs_when_it_is_sent_again() {
    doc_queue_stop_case(true).await;
}

/// A chat on a computer: its messages arrive as commands of the server, and
/// what became of each is reported to it.
struct Chat {
    root: tempfile::TempDir,
    fixture: Arc<ModelFixture>,
    /// The model requests that fail, by their number.
    failing: Arc<Failing>,
    core: Arc<crate::EngineCore>,
    facts: Arc<Mutex<Vec<(String, crate::execution_progress::State)>>>,
}
struct Failing {
    model: Arc<ModelFixture>,
    asked: std::sync::atomic::AtomicUsize,
    failures: Mutex<BTreeMap<usize, Error>>,
    /// Where the model list comes from, if not from `model`.
    list: Mutex<Option<HarnessModels>>,
}
impl Failing {
    fn new(model: Arc<ModelFixture>) -> Self {
        Self {
            model,
            asked: Default::default(),
            failures: Default::default(),
            list: Default::default(),
        }
    }
}
#[async_trait]
impl Models for Failing {
    async fn inventory(
        &self,
        refresh: bool,
        stop: &CancellationToken,
    ) -> Result<Vec<HarnessModel>, Error> {
        let list = lock(&self.list).clone();
        match list {
            Some(list) => list.models(refresh, stop).await,
            None => self.model.inventory(refresh, stop).await,
        }
    }
    async fn request(&self, input: ModelInput) -> Result<ModelOutput, Error> {
        let number = self.asked.fetch_add(1, Ordering::SeqCst) + 1;
        let failure = lock(&self.failures).remove(&number);
        match failure {
            Some(error) => Err(error),
            None => self.model.request(input).await,
        }
    }
    fn remove_root(&self, root: &str) {
        self.model.remove_root(root);
    }
}
fn copy(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let to = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &to);
        } else {
            std::fs::copy(entry.path(), to).unwrap();
        }
    }
}
impl Chat {
    /// A person's own computer, which picks its turns up again by itself.
    const LOCAL: &str = "local";
    fn new(replies: Vec<ModelOutput>) -> Self {
        Self::on(tempfile::tempdir().unwrap(), replies)
    }
    fn local(replies: Vec<ModelOutput>) -> Self {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join(Self::LOCAL), "").unwrap();
        Self::on(root, replies)
    }
    fn on(root: tempfile::TempDir, replies: Vec<ModelOutput>) -> Self {
        let fixture = ModelFixture::new(replies);
        let failing = Arc::new(Failing::new(fixture.clone()));
        let facts = Arc::default();
        let core = Self::start(&root, &failing, &facts);
        let cwd = Some(root.path().to_string_lossy().into_owned());
        core.workspace
            .create_chat("chat", None, Some(&core.device_id), None, cwd)
            .unwrap();
        core.workspace.rename_chat("chat", "Pre-titled").unwrap();
        Self {
            root,
            fixture,
            failing,
            core,
            facts,
        }
    }
    fn start(
        root: &tempfile::TempDir,
        models: &Arc<Failing>,
        facts: &Arc<Mutex<Vec<(String, crate::execution_progress::State)>>>,
    ) -> Arc<crate::EngineCore> {
        let registry = Arc::new(crate::HarnessRegistry::new());
        let engine = root.path().join("engine");
        let local = root.path().join(Self::LOCAL).exists();
        let profile = crate::EngineProfile::legacy_personal(&engine, "owner");
        let core = crate::EngineCore::assemble_with_profile(
            if local {
                profile
            } else {
                profile
                    .with_durable_command_commits()
                    .with_managed_recovery()
            },
            registry.clone(),
            HarnessId::Zuse,
            None,
        )
        .unwrap();
        registry.register(Arc::new(NativeHarness {
            models: models.clone(),
            device_id: core.device_id.clone(),
            ..harness(root.path(), models.model.clone())
        }));
        let runtime = &core.chat_runtime;
        if !local {
            runtime.require_canonical_commands();
        }
        let observed = facts.clone();
        runtime
            .set_execution_observer(Arc::new(move |fact| {
                lock(&observed).push((fact.message_id.clone(), fact.state));
                Ok(())
            }))
            .unwrap();
        Arc::new(core)
    }
    /// The computer starts again: a new process with what was saved.
    async fn restart(self) -> Self {
        self.restart_with(&[]).await
    }
    /// What `part` of the computer's disk has right now.
    fn save(&self, part: &'static str) -> (&'static str, tempfile::TempDir) {
        let saved = tempfile::tempdir().unwrap();
        copy(&self.root.path().join(part), saved.path());
        (part, saved)
    }
    /// The process died when these were saved, and what came after is lost.
    async fn restart_with(self, saved: &[(&'static str, tempfile::TempDir)]) -> Self {
        let Self {
            root,
            fixture,
            failing,
            core,
            facts,
        } = self;
        core.shutdown().await;
        drop(core);
        for (part, saved) in saved {
            let part = root.path().join(part);
            std::fs::remove_dir_all(&part).unwrap();
            copy(saved.path(), &part);
        }
        let core = Self::start(&root, &failing, &facts);
        core.chat_runtime.kick();
        Self {
            root,
            fixture,
            failing,
            core,
            facts,
        }
    }
    /// The server's `attempt` at `message`; a Retry is the next one.
    async fn send(&self, message: &str, attempt: usize) {
        self.send_to("chat", message, attempt, &Self::says(message))
            .await;
    }
    async fn send_to(&self, chat: &str, message: &str, attempt: usize, text: &str) {
        let request = RunRequest {
            prompt: text.into(),
            auto_approve: true,
            sandbox: SandboxLevel::DangerFullAccess,
            ..request(self.root.path())
        };
        let entry = serde_json::from_value(json!({
            "id": format!("{message}:{attempt}"),
            "issuedBy": "cloud-mailbox:hmac-sha256:fixture",
            "issuedAt": crate::now_ms(),
            "expiresAt": 9_007_199_254_740_991i64,
            "status": "pending",
            "payload": {"kind":"run","messageId":message,"request":request},
        }));
        let runtime = &self.core.chat_runtime;
        runtime.admit(chat, entry.unwrap(), None).await.unwrap();
        runtime.drain(chat).await.unwrap();
    }
    /// The command `id` as the server sends it, to end the turn of "one".
    async fn stop_as(&self, id: &str) {
        let entry = serde_json::from_value(json!({
            "id": id,
            "issuedBy": "cloud-mailbox:hmac-sha256:fixture",
            "issuedAt": crate::now_ms(),
            "expiresAt": 9_007_199_254_740_991i64,
            "status": "pending",
            "payload": {"kind":"interrupt"},
        }));
        let runtime = &self.core.chat_runtime;
        let target = Some(("one:1", "one"));
        runtime.bind_interrupt("chat", id, target).unwrap();
        runtime.admit("chat", entry.unwrap(), None).await.unwrap();
        runtime.drain("chat").await.unwrap();
        assert_eq!(
            self.ended("one", 1).await,
            crate::execution_progress::State::Cancelled
        );
    }
    fn says(message: &str) -> String {
        format!("the words of {message}")
    }
    /// How the `attempt` at `message` ended, once it has.
    async fn ended(&self, message: &str, attempt: usize) -> crate::execution_progress::State {
        use crate::execution_progress::State;
        let end = || {
            let facts = lock(&self.facts);
            let of = facts.iter().filter(|(id, _)| id == message);
            of.map(|(_, state)| *state)
                .filter(|state| !matches!(state, State::Running | State::WaitingInput))
                .nth(attempt - 1)
        };
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Some(state) = end() {
                    return state;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{message} never ends: {:?}", lock(&self.facts)))
    }
    /// The model works on a request and answers when the test lets it.
    async fn working(&self) {
        tokio::time::timeout(Duration::from_secs(10), self.fixture.blocked.notified())
            .await
            .expect("the turn works");
    }
    fn go_on(&self) {
        self.fixture.block_root.store(false, Ordering::Release);
        self.fixture.release.notify_one();
    }
    fn shown(&self) -> String {
        self.shown_in("chat")
    }
    fn shown_in(&self, chat: &str) -> String {
        let doc = self.core.doc_host.open(chat).unwrap();
        format!("{:?}", doc.writer().read_entries().unwrap())
    }
    fn fail(&self, request: usize, code: &str, status: Option<u16>) {
        let code = code.into();
        lock(&self.failing.failures).insert(request, Error::Model { code, status });
    }
    /// The agent's saved conversation.
    fn saved(&self) -> zuse_harness::Checkpoint {
        use sha2::{Digest, Sha256};
        let root = lock(&self.fixture.seen)[0].root.clone();
        let journal = self.root.path().join("profile").join("harness");
        let journal = journal.join(format!("{:x}", Sha256::digest(root.as_bytes())));
        let state = zuse_harness::journal::JournalStore::inspect(&journal);
        state.unwrap().unwrap()
    }
    /// Whether `message` waits unread in the agent's saved mailbox.
    fn has_mail(&self, message: &str) -> bool {
        has_mail(self.root.path(), &self.fixture, message)
    }
    fn asked(&self) -> usize {
        self.failing.asked.load(Ordering::SeqCst)
    }
    /// The model's last request has exactly these messages, each once and in
    /// this order.
    fn agent_knows(&self, messages: &[&str]) {
        let seen = lock(&self.fixture.seen);
        let last = seen.last().expect("the model was asked").messages.iter();
        let said = last
            .filter(|message| message.role == Role::User)
            .map(|message| message.content.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        let known = said.split("the words of ").skip(1).map(|text| {
            text.split(|letter: char| !letter.is_alphanumeric())
                .next()
                .unwrap()
        });
        assert_eq!(known.collect::<Vec<_>>(), messages, "{said}");
    }
    /// How often the model's last request has the words of `message`.
    fn heard(&self, message: &str) -> usize {
        let seen = lock(&self.fixture.seen);
        let messages = &seen.last().expect("the model was asked").messages;
        let messages = serde_json::to_string(messages).unwrap();
        messages.matches(&Self::says(message)).count()
    }
}

/// A message stopped while the agent still checks the sign-ins for it ends as
/// stopped, without reaching the model, and its Retry is answered.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_stopped_while_it_waits_for_the_sign_ins_can_be_sent_again() {
    use crate::execution_progress::State;
    let chat = Chat::new(vec![]);
    chat.send("first", 1).await;
    assert_eq!(chat.ended("first", 1).await, State::Completed);
    let accounts = Arc::new(Unanswered::default());
    *lock(&chat.failing.list) = Some(accounts.models());
    chat.send("early", 1).await;
    accounts.asked().await;
    let sessions = &chat.core.sessions;
    assert!(
        sessions
            .stop_admitted_message("chat", "early", None)
            .await
            .unwrap()
    );
    assert_eq!(chat.ended("early", 1).await, State::Cancelled);
    assert_eq!(chat.asked(), 1, "it never reached the model");
    *lock(&chat.failing.list) = None;
    chat.send("early", 2).await;
    assert_eq!(chat.ended("early", 2).await, State::Completed);
    assert_eq!(chat.heard("early"), 1);
    assert_eq!(chat.asked(), 2);
    chat.core.shutdown().await;
}

/// The turn fails, a person presses Retry: the model is asked once more, with
/// the message in the conversation once, and its answer arrives.
async fn a_retry_answers_after(code: &str, status: Option<u16>) {
    use crate::execution_progress::State;
    let chat = Chat::new(vec![output("here is the answer", vec![])]);
    chat.fail(1, code, status);
    chat.send("one", 1).await;
    let first = chat.ended("one", 1).await;
    assert!(matches!(first, State::Failed(_)), "{first:?}");

    chat.send("one", 2).await;
    assert_eq!(chat.ended("one", 2).await, State::Completed);
    assert_eq!(chat.asked(), 2);
    assert_eq!(chat.heard("one"), 1);
    let shown = chat.shown();
    assert!(shown.contains("here is the answer"), "{shown}");
    chat.core.shutdown().await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retry_after_a_refused_sign_in_is_answered() {
    a_retry_answers_after("model_reauthorization_required", Some(401)).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retry_after_a_stalled_model_is_answered() {
    a_retry_answers_after("managed_inference_model_stalled", None).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retry_after_a_provider_error_is_answered() {
    a_retry_answers_after("model_request_failed", Some(500)).await;
}
/// What the turn did before it failed is not done again.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retry_after_a_tool_ran_does_not_run_it_again() {
    use crate::execution_progress::State;
    let write = json!({"path":"made.txt","content":"once","expected_hash":null});
    let chat = Chat::new(vec![
        output("writing", vec![call("write", "write_file", write)]),
        output("written", vec![]),
    ]);
    chat.fail(2, "model_request_failed", Some(500));
    chat.send("one", 1).await;
    let first = chat.ended("one", 1).await;
    assert!(matches!(first, State::Failed(_)), "{first:?}");
    let made = chat.root.path().join("made.txt");
    assert_eq!(std::fs::read_to_string(&made).unwrap(), "once");
    std::fs::remove_file(&made).unwrap();

    chat.send("one", 2).await;
    assert_eq!(chat.ended("one", 2).await, State::Completed);
    assert!(!made.exists(), "the tool ran a second time");
    assert_eq!(chat.asked(), 3);
    assert_eq!(chat.heard("one"), 1);
    {
        let seen = lock(&chat.fixture.seen);
        let messages = seen.last().unwrap().messages.iter();
        let results = messages.filter(|message| message.role == Role::Tool);
        assert_eq!(results.count(), 1);
    }
    chat.core.shutdown().await;
}
/// Another message ran in between, so the conversation is not waiting for an
/// answer to the failed one any more. Its Retry is a new turn all the same,
/// with an agent that still runs and with one that starts for it.
async fn a_retry_runs_after_another_message(restart: bool) {
    use crate::execution_progress::State;
    let mut chat = Chat::new(vec![]);
    chat.fail(1, "model_reauthorization_required", Some(401));
    chat.send("one", 1).await;
    let first = chat.ended("one", 1).await;
    assert!(matches!(first, State::Failed(_)), "{first:?}");
    chat.send("two", 1).await;
    assert_eq!(chat.ended("two", 1).await, State::Completed);
    if restart {
        chat = chat.restart().await;
    }
    chat.send("one", 2).await;
    assert_eq!(chat.ended("one", 2).await, State::Completed);
    assert_eq!(chat.asked(), 3);
    {
        let seen = lock(&chat.fixture.seen);
        let messages = seen.last().unwrap().messages.iter();
        let last = messages.last().unwrap();
        assert_eq!(last.role, Role::User);
        assert!(last.content.to_string().contains(&Chat::says("one")));
    }
    chat.core.shutdown().await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retry_runs_after_another_message_with_the_same_agent() {
    a_retry_runs_after_another_message(false).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retry_runs_after_another_message_with_a_new_agent() {
    a_retry_runs_after_another_message(true).await;
}

/// A Stop drops the follow-up its agent hasn't read, and the computer starts
/// again right after it. Nothing brings the follow-up back but its Retry.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_after_a_stop_never_runs_the_message_it_dropped() {
    use crate::execution_progress::State;
    let chat = Chat::new(vec![]);
    chat.fixture.block_root.store(true, Ordering::Release);
    chat.send("one", 1).await;
    chat.working().await;
    chat.send("two", 1).await;
    let runtime = &chat.core.chat_runtime;
    let target = Some(("one:1", "one"));
    runtime.bind_interrupt("chat", "stop", target).unwrap();
    let stop = chat
        .core
        .sessions
        .stop_admitted_message("chat", "one", None);
    assert!(stop.await.unwrap());
    assert_eq!(chat.ended("one", 1).await, State::Cancelled);
    assert_eq!(chat.ended("two", 1).await, State::Cancelled);
    chat.fixture.block_root.store(false, Ordering::Release);

    let chat = chat.restart().await;
    // Whatever the new process does by itself comes before this turn.
    chat.send("three", 1).await;
    assert_eq!(chat.ended("three", 1).await, State::Completed);
    assert_eq!(chat.asked(), 2);
    assert_eq!(chat.heard("two"), 0);

    chat.send("two", 2).await;
    assert_eq!(chat.ended("two", 2).await, State::Completed);
    assert_eq!(chat.asked(), 3);
    assert_eq!(chat.heard("two"), 1);
    chat.core.shutdown().await;
}

/// An update replaces the process right after the agent saved its answer, and
/// before anyone was told of the end. The new process brings the turn back: it
/// ends with that answer, and neither the model nor a tool works again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_update_after_the_answer_was_saved_never_runs_the_turn_again() {
    use crate::execution_progress::State;
    let write = json!({"path":"made.txt","content":"once","expected_hash":null});
    let chat = Chat::local(vec![
        output("writing", vec![call("write", "write_file", write)]),
        output("here is the answer", vec![]),
    ]);
    chat.fixture.block_root.store(true, Ordering::Release);
    chat.send("one", 1).await;
    chat.working().await;
    chat.core.sessions.checkpoint_for_update().unwrap();
    let before_the_end = chat.save("engine");
    chat.go_on();
    assert_eq!(chat.ended("one", 1).await, State::Completed);
    assert_eq!(chat.asked(), 2);
    let made = chat.root.path().join("made.txt");
    assert_eq!(std::fs::read_to_string(&made).unwrap(), "once");
    std::fs::remove_file(&made).unwrap();

    let chat = chat.restart_with(&[before_the_end]).await;
    // The command that carried the message ends too: this one was cut off.
    let completed = || {
        let facts = lock(&chat.facts);
        let end = ("one".to_owned(), State::Completed);
        facts.iter().filter(|fact| **fact == end).count()
    };
    let back = tokio::time::timeout(Duration::from_secs(10), async {
        while completed() < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    });
    assert!(back.await.is_ok(), "{:?}", lock(&chat.facts));
    assert_eq!(chat.asked(), 2, "the model was asked again");
    assert!(!made.exists(), "the tool ran a second time");
    let shown = chat.shown();
    assert!(shown.contains("here is the answer"), "{shown}");
    chat.core.shutdown().await;
}

/// The person's messages in `history`, each by its name, and where it says that
/// a turn was stopped.
fn outline(history: &[zuse_harness::Message]) -> Vec<String> {
    let said = history.iter().filter(|message| message.role == Role::User);
    said.map(|message| {
        if message.is_called_off() {
            return "STOPPED".into();
        }
        let text = message.plain();
        let name = text.split("the words of ").nth(1).unwrap_or(&text);
        name.split_whitespace()
            .next()
            .unwrap_or_default()
            .to_owned()
    })
    .collect()
}
/// A person stops "one" before any text; then comes another message, or its
/// Retry. The model hears that "one" was stopped, and a Retry asks for it anew:
/// whole, behind the note. The person never sees the note.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_message_runs_again_only_when_it_is_sent_again() {
    use crate::execution_progress::State;
    for restart in [false, true] {
        for next in ["one", "two"] {
            let mut chat = Chat::new(vec![]);
            chat.fixture.block_root.store(true, Ordering::Release);
            chat.send("one", 1).await;
            chat.working().await;
            chat.stop_as("stop").await;
            chat.fixture.block_root.store(false, Ordering::Release);
            if restart {
                chat = chat.restart().await;
            }
            let attempt = if next == "one" { 2 } else { 1 };
            chat.send(next, attempt).await;
            assert_eq!(chat.ended(next, attempt).await, State::Completed);
            let heard = |chat: &Chat| {
                let seen = lock(&chat.fixture.seen);
                outline(&seen.last().unwrap().messages)
            };
            assert_eq!(heard(&chat), ["one", "STOPPED", next]);
            if next == "two" {
                chat.send("one", 2).await;
                assert_eq!(chat.ended("one", 2).await, State::Completed);
                assert_eq!(heard(&chat), ["one", "STOPPED", "two", "one"]);
            }
            let shown = chat.shown();
            assert!(!shown.contains("not from the person"), "{shown}");
            chat.core.shutdown().await;
        }
    }
}
/// The turn ends in the middle, but nobody stopped it: the conversation does not
/// call it off, and the same message is answered when it comes again. (It is in
/// there twice if the end came before anyone was told that it was read.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_nobody_stopped_is_not_called_off() {
    use crate::execution_progress::State;
    for why in [
        "crash",
        "restart",
        "memory",
        "move away",
        "move here",
        "send now",
        "account",
    ] {
        let mut chat = Chat::new(vec![]);
        chat.fixture.block_root.store(true, Ordering::Release);
        chat.send("one", 1).await;
        chat.working().await;
        let docs = chat.core.doc_host.clone();
        match why {
            "crash" => chat = dies(chat).await,
            "restart" => {
                chat.fixture.block_root.store(false, Ordering::Release);
                chat = chat.restart().await;
            }
            "memory" => assert!(docs.stop_for_memory("chat", "No memory").await.unwrap()),
            "move away" => {
                let chat = docs.open("chat").unwrap();
                assert!(docs.stop_turn_for_handoff(&chat).await.unwrap());
            }
            "move here" => chat.stop_as("handoff-interrupt-1").await,
            "send now" => chat.stop_as("interrupt:1").await,
            _ => assert!(chat.core.sessions.terminate("chat").await.unwrap()),
        }
        chat.fixture.block_root.store(false, Ordering::Release);
        let known = |chat: &Chat| outline(&chat.saved().agents[0].history);
        assert_eq!(known(&chat), ["one"], "{why}");
        lock(&chat.facts).clear();
        chat.send("one", 2).await;
        assert_eq!(chat.ended("one", 1).await, State::Completed, "{why}");
        assert!(known(&chat).iter().all(|said| said == "one"), "{why}");
        chat.core.shutdown().await;
    }
}

/// The agent works on "one" and has not read `unread`.
async fn works_with_unread(chat: &Chat, unread: &[&str]) {
    chat.fixture.block_root.store(true, Ordering::Release);
    chat.send("one", 1).await;
    chat.working().await;
    for message in unread {
        chat.send(message, 1).await;
    }
    tokio::time::timeout(Duration::from_secs(10), async {
        while !unread.iter().all(|id| chat.has_mail(id)) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the agent has them");
}
/// The process dies right now, and another one starts.
async fn dies(chat: Chat) -> Chat {
    let died = [chat.save("engine"), chat.save("profile")];
    // The next process may start to work at once.
    chat.fixture.block_root.store(false, Ordering::Release);
    let chat = chat.restart_with(&died).await;
    lock(&chat.facts).clear();
    chat
}

/// The server sends each message a dead process left unread again. Each is
/// answered once, by a turn of its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn follow_ups_a_crash_left_unread_are_answered_once_each() {
    use crate::execution_progress::State;
    let chat = Chat::new(vec![]);
    works_with_unread(&chat, &["two", "three"]).await;
    let chat = dies(chat).await;
    let asked = chat.asked();
    for message in ["one", "two", "three"] {
        chat.send(message, 2).await;
        assert_eq!(chat.ended(message, 1).await, State::Completed, "{message}");
    }
    chat.send("four", 1).await;
    assert_eq!(chat.ended("four", 1).await, State::Completed);
    assert_eq!(chat.asked(), asked + 4, "one turn for each");
    chat.agent_knows(&["one", "two", "three", "four"]);
    chat.core.shutdown().await;
}

/// They come back quickly, with what was typed since behind them, and before
/// anyone asks for the turn that was cut off. The agent has them in the order
/// they were typed, none missing and none twice.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn follow_ups_a_crash_left_unread_keep_their_order() {
    use crate::execution_progress::State;
    let chat = Chat::new(vec![]);
    works_with_unread(&chat, &["two", "three"]).await;
    let chat = dies(chat).await;
    chat.send("two", 2).await;
    chat.send("three", 2).await;
    chat.send("four", 1).await;
    for message in ["two", "three", "four"] {
        assert_eq!(chat.ended(message, 1).await, State::Completed, "{message}");
    }
    chat.agent_knows(&["one", "two", "three", "four"]);
    chat.core.shutdown().await;
}

/// A process ended with a message unread, and the person read that it failed.
/// The next message is not answered together with it, and its Retry is a turn
/// like any other: the model is asked, and the answer arrives.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retry_of_a_message_an_earlier_process_left_unread_is_answered() {
    use crate::execution_progress::State;
    let chat = Chat::new(vec![]);
    works_with_unread(&chat, &["two"]).await;
    let chat = dies(chat).await;
    chat.send("next", 1).await;
    assert_eq!(chat.ended("next", 1).await, State::Completed);
    let asked = chat.asked();

    chat.send("two", 2).await;
    assert_eq!(chat.ended("two", 1).await, State::Completed);
    assert_eq!(chat.asked(), asked + 1, "the model is asked");
    chat.agent_knows(&["one", "next", "two"]);
    chat.core.shutdown().await;
}

/// The process dies when the model has a follow-up and has not answered. Sent
/// again, it goes on from there: the agent does not hear it a second time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_follow_up_the_model_had_before_a_crash_is_not_said_twice() {
    use crate::execution_progress::State;
    let write = json!({"path":"made.txt","content":"once","expected_hash":null});
    let writes = output("writing", vec![call("write", "write_file", write)]);
    let chat = Chat::new(vec![writes]);
    works_with_unread(&chat, &["two"]).await;
    // The next request has the follow-up, and gets no answer either.
    chat.fixture.release.notify_one();
    chat.working().await;
    assert_eq!(chat.heard("two"), 1);
    let chat = dies(chat).await;
    let asked = chat.asked();

    chat.send("two", 2).await;
    assert_eq!(chat.ended("two", 1).await, State::Completed);
    assert_eq!(chat.asked(), asked + 1);
    chat.agent_knows(&["one", "two"]);
    chat.core.shutdown().await;
}

/// Mail nobody sends again (what a background command said, a turn the
/// computer started itself) stays, and the next turn reads it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mail_that_is_no_message_of_the_server_survives_a_crash() {
    use crate::execution_progress::State;
    let chat = Chat::new(vec![]);
    works_with_unread(&chat, &["two"]).await;
    let root = lock(&chat.fixture.seen)[0].root.clone();
    let died = [chat.save("engine"), chat.save("profile")];
    {
        let store = zuse_harness::native::RootStore::acquire(died[1].1.path(), &root).unwrap();
        let mut state = store.load().unwrap().unwrap();
        state.notifications.insert("process:1".into());
        let agent = state.agents.iter_mut().find(|agent| agent.id == root);
        agent.unwrap().mailbox.push(zuse_harness::Mail {
            id: "process:1".into(),
            text: Chat::says("the background command"),
            images: vec![],
        });
        store.save(&state).unwrap();
    }
    chat.fixture.block_root.store(false, Ordering::Release);
    let chat = chat.restart_with(&died).await;
    lock(&chat.facts).clear();
    chat.send("next", 1).await;
    assert_eq!(chat.ended("next", 1).await, State::Completed);
    assert_eq!(chat.heard("the background command"), 1);
    chat.core.shutdown().await;
}

/// Nobody sends a message again on a person's own computer. What its agent had
/// not read is still there, and is read with the turn that goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_follow_up_left_unread_on_a_persons_own_computer_is_read() {
    let chat = Chat::local(vec![]);
    works_with_unread(&chat, &["two"]).await;
    let chat = dies(chat).await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while chat.has_mail("two") {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the turn that goes on reads it");
    chat.core.shutdown().await;
}

/// Earlier versions marked a message a Stop dropped as refused for good. A
/// chat that still has such a mark runs the message like any other.
#[tokio::test]
async fn a_mark_an_earlier_version_left_on_a_stopped_message_refuses_nothing() {
    use zuse_harness::native::RootStore;
    let root = tempfile::tempdir().unwrap();
    let fixture = ModelFixture::new(vec![]);
    let harness = harness(root.path(), fixture.clone());
    let run = |message: &str, prompt: &str, resume: Option<String>| {
        let (controls, steering, _) = run_controls();
        let identity = RunIdentity {
            chat_id: "chat-a".into(),
            message_id: message.into(),
            answers: vec![],
            resumed: false,
            sent_again: vec![],
        };
        let request = RunRequest {
            prompt: prompt.into(),
            resume,
            ..request(root.path())
        };
        (request, controls, identity, steering)
    };
    let (request, controls, identity, _steering) = run("first", "hello", None);
    let stream = harness.run_delivery(request, controls, identity).await;
    let mut stream = stream.unwrap();
    let first = turn(&mut stream).await;
    let session = first.iter().find_map(|event| match event {
        AgentEvent::SessionStarted { session_id, .. } => Some(session_id.clone()),
        _ => None,
    });
    drop(stream);
    retired(&fixture).await;
    {
        let store = RootStore::acquire(&harness.profile, session.as_ref().unwrap()).unwrap();
        let mut state = store.load().unwrap().unwrap();
        for id in ["stopped", "steered"] {
            state.notifications.insert(id.into());
            state.cancelled_notifications.insert(id.into());
        }
        store.save(&state).unwrap();
    }
    let asked = |text: &str| {
        lock(&fixture.seen).last().is_some_and(|seen| {
            serde_json::to_string(&seen.messages)
                .unwrap()
                .contains(text)
        })
    };
    let answered = |events: &[AgentEvent]| {
        matches!(
            events.last(),
            Some(AgentEvent::Done {
                status: DoneStatus::Completed,
                ..
            })
        )
    };
    let (request, controls, identity, steering) = run("stopped", "sent once more", session);
    let stream = harness.run_delivery(request, controls, identity).await;
    let mut stream = stream.unwrap();
    assert!(answered(&turn(&mut stream).await));
    assert!(asked("sent once more"));
    // The same for one that reaches an agent that is running already.
    let mut message = SteerMessage::text("this one too");
    message.message_id = Some("steered".into());
    steering.send(message).await.unwrap();
    let next = tokio::time::timeout(Duration::from_secs(5), turn(&mut stream)).await;
    assert!(answered(&next.expect("the message runs")));
    assert!(asked("this one too"));
    drop(stream);
    retired(&fixture).await;
}

/// An attempt the host brings back after its answer was saved never runs again.
#[tokio::test]
async fn initial_delivery_replay_finds_its_journal_without_a_saved_cursor_or_attachment() {
    use zuse_harness::native::RootStore;
    let root = tempfile::tempdir().unwrap();
    let fixture = ModelFixture::new(vec![]);
    let harness = harness(root.path(), fixture.clone());
    let identity = RunIdentity {
        chat_id: "chat-a".into(),
        message_id: "first".into(),
        answers: vec![],
        resumed: true,
        sent_again: vec![],
    };
    let original = request(root.path());
    let (controls, _, _) = run_controls();
    let mut stream = harness
        .run_delivery(original.clone(), controls, identity.clone())
        .await
        .unwrap();
    let first = turn(&mut stream).await;
    let session = first
        .iter()
        .find_map(|e| match e {
            AgentEvent::SessionStarted { session_id, .. } => Some(session_id.clone()),
            _ => None,
        })
        .unwrap();
    drop(stream);
    retired(&fixture).await;
    let before = {
        let store = RootStore::acquire(&harness.profile, &session).unwrap();
        let state = store.load().unwrap().unwrap();
        assert!(state.consumed_notifications.contains_key("first"));
        journal_files(store.directory())
    };
    let (controls, _, _) = run_controls();
    let replay = harness
        .run_delivery(
            RunRequest {
                prompt: "Must not execute again".into(),
                model: Some("unavailable-retry-model".into()),
                attachments: vec![root.path().join("removed.png").to_string_lossy().into()],
                ..original.clone()
            },
            controls,
            identity.clone(),
        )
        .await
        .unwrap();
    assert!(RootStore::acquire(&harness.profile, &session).is_err());
    let replay = replay
        .collect::<Vec<_>>()
        .await
        .into_iter()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert!(replay.iter().any(
        |e| matches!(e, AgentEvent::DeliveryAcknowledged { message_id } if message_id == "first")
    ));
    assert!(replay.iter().any(|e| matches!(e, AgentEvent::SessionStarted { session_id, model, .. } if session_id == &session && model == "chatgpt/fixture")));
    assert!(
        replay
            .iter()
            .any(|e| matches!(e, AgentEvent::TextDelta { text } if text == "continued"))
    );
    assert!(matches!(
        replay.last(),
        Some(AgentEvent::Done {
            status: DoneStatus::Completed,
            ..
        })
    ));
    assert_eq!(lock(&fixture.seen).len(), 1);
    {
        let store = RootStore::acquire(&harness.profile, &session).unwrap();
        assert_eq!(journal_files(store.directory()), before);
    }
    // The same message ID in another chat has an independent namespace.
    let (controls, _, _) = run_controls();
    let mut other = harness
        .run_delivery(
            original.clone(),
            controls,
            RunIdentity {
                chat_id: "chat-b".into(),
                ..identity
            },
        )
        .await
        .unwrap();
    let events = turn(&mut other).await;
    assert!(events.iter().any(
        |e| matches!(e, AgentEvent::SessionStarted { session_id, .. } if session_id != &session)
    ));
    drop(other);
    retired(&fixture).await;
    // Continuing the original journal requires a new, explicit message.
    let (controls, _, _) = run_controls();
    let mut next = harness
        .run_delivery(
            RunRequest {
                resume: Some(session),
                prompt: "Continue deliberately".into(),
                ..original
            },
            controls,
            RunIdentity {
                chat_id: "chat-a".into(),
                message_id: "next".into(),
                answers: vec![],
                resumed: false,
                sent_again: vec![],
            },
        )
        .await
        .unwrap();
    turn(&mut next).await;
    assert_eq!(lock(&fixture.seen).len(), 3);
    drop(next);
    retired(&fixture).await;
}

#[tokio::test]
async fn crashed_initial_model_request_continues_its_saved_history_without_duplicate_input() {
    use sha2::{Digest, Sha256};
    use zuse_harness::native::RootStore;
    let root = tempfile::tempdir().unwrap();
    let fixture = ModelFixture::new(vec![]);
    fixture.block_root.store(true, Ordering::Release);
    let harness = harness(root.path(), fixture.clone());
    let identity = RunIdentity {
        chat_id: "chat".into(),
        message_id: "first".into(),
        answers: vec![],
        resumed: true,
        sent_again: vec![],
    };
    let original = request(root.path());
    let (controls, _, _) = run_controls();
    let stream = harness
        .run_delivery(original.clone(), controls, identity.clone())
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), fixture.blocked.notified())
        .await
        .unwrap();
    let session = lock(&fixture.seen)[0].root.clone();
    let path = harness
        .profile
        .join("harness")
        .join(format!("{:x}", Sha256::digest(session.as_bytes())));
    // Preserve the exact on-disk state at process death during the model call.
    let crashed = zuse_harness::journal::JournalStore::inspect(&path)
        .unwrap()
        .unwrap();
    assert_eq!(
        crashed.agent(&session).unwrap().status,
        zuse_harness::Status::Running
    );
    assert!(crashed.consumed_notifications.contains_key("first"));
    drop(stream);
    retired(&fixture).await;
    {
        let store = RootStore::acquire(&harness.profile, &session).unwrap();
        store.load().unwrap();
        store.save(&crashed).unwrap();
    }
    fixture.block_root.store(false, Ordering::Release);
    let (controls, _, _) = run_controls();
    let mut resumed = harness
        .run_delivery(
            RunRequest {
                prompt: "Must not be added again".into(),
                attachments: vec![root.path().join("removed.png").to_string_lossy().into()],
                ..original
            },
            controls,
            identity,
        )
        .await
        .unwrap();
    let events = turn(&mut resumed).await;
    assert!(matches!(
        events.last(),
        Some(AgentEvent::Done {
            status: DoneStatus::Completed,
            ..
        })
    ));
    {
        let seen = lock(&fixture.seen);
        assert_eq!(seen.len(), 2);
        let messages = serde_json::to_string(&seen.last().unwrap().messages).unwrap();
        assert_eq!(messages.matches("Implement this").count(), 1);
        assert!(!messages.contains("Must not be added again"));
    }
    drop(resumed);
    retired(&fixture).await;
}

fn journal_files(directory: &std::path::Path) -> Vec<(String, Vec<u8>)> {
    ["snapshot.json", "transitions.log"]
        .into_iter()
        .filter_map(|name| {
            std::fs::read(directory.join(name))
                .ok()
                .map(|bytes| (name.to_owned(), bytes))
        })
        .collect()
}

struct Inventory(Vec<&'static str>);
#[async_trait]
impl Models for Inventory {
    async fn inventory(&self, _: bool, _: &CancellationToken) -> Result<Vec<HarnessModel>, Error> {
        Ok(self
            .0
            .iter()
            .map(|id| HarnessModel {
                description: None,
                reasoning_levels: None,
                id: (*id).into(),
                label: (*id).into(),
                context_window_tokens: Some(100000),
                auto_compact_token_limit: None,
                effective_context_window_percent: None,
                unlimited: false,
            })
            .collect())
    }
    async fn request(&self, _: ModelInput) -> Result<ModelOutput, Error> {
        unreachable!("selection never calls the model")
    }
    fn remove_root(&self, _: &str) {}
    fn supports_managed_inference(&self) -> bool {
        true
    }
}

#[tokio::test]
async fn credit_billed_models_are_never_picked_automatically() {
    let root = tempfile::tempdir().unwrap();
    let cancel = CancellationToken::new();
    let mut unpicked = request(root.path());
    unpicked.model = None;
    let with = |ids: Vec<&'static str>| NativeHarness {
        models: Arc::new(Inventory(ids)),
        ..harness(root.path(), ModelFixture::new(vec![]))
    };
    // A paid model listed first still yields to the user's own sign-in.
    let mixed = with(vec!["managed/glm", "local/codex/gpt"]);
    assert_eq!(
        mixed.options(&unpicked, &cancel).await.unwrap().model,
        "local/codex/gpt"
    );
    // Only paid models: the user must choose one.
    let paid = with(vec!["managed/glm"]);
    assert!(paid.options(&unpicked, &cancel).await.is_err());
    let mut picked = unpicked.clone();
    picked.model = Some("managed/glm".into());
    assert_eq!(
        paid.options(&picked, &cancel).await.unwrap().model,
        "managed/glm"
    );
}

#[tokio::test]
async fn a_retained_local_credit_model_directs_the_user_to_cloud() {
    let root = tempfile::tempdir().unwrap();
    let harness = harness(root.path(), ModelFixture::new(vec![]));
    let mut request = request(root.path());
    request.model = Some("managed/fixture".into());
    let error = harness
        .options(&request, &CancellationToken::new())
        .await
        .err()
        .unwrap();
    assert!(error.to_string().contains("Start a Cloud chat"));
}

#[tokio::test]
async fn legacy_models_resolve_for_existing_turns_but_are_hidden_from_the_catalog() {
    let root = tempfile::tempdir().unwrap();
    let harness = NativeHarness {
        models: Arc::new(Inventory(vec![
            "local/claude/fixture",
            "local/codex/fixture",
        ])),
        ..harness(root.path(), ModelFixture::new(vec![]))
    };
    let mut request = request(root.path());
    request.model = Some("local/claude/fixture".into());
    assert_eq!(
        harness
            .options(&request, &CancellationToken::new())
            .await
            .unwrap()
            .model,
        "local/claude/fixture"
    );
    request.model = None;
    assert_eq!(
        harness
            .options(&request, &CancellationToken::new())
            .await
            .unwrap()
            .model,
        "local/codex/fixture"
    );
    let catalog = harness.model_catalog(false).await.unwrap();
    assert_eq!(catalog.models.len(), 1);
    assert_eq!(catalog.models[0].id, "local/codex/fixture");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interrupted_intern_command_reaches_authorization_after_native_restart() {
    let root = tempfile::tempdir().unwrap();
    let fixture = ModelFixture::new(vec![output(
        "Updating",
        vec![call(
            "digest",
            "zuse_intern_command",
            json!({
                "commandId":"digest-v2", "internId":"board",
                "action":{"type":"writeFile","path":"DIGEST.md","content":"ready","expectedVersion":1}
            }),
        )],
    )]);
    let harness = harness(root.path(), fixture.clone());
    let mut req = request(root.path());
    req.mcp = Some(McpServer {
        name: "zuse".into(),
        env: [
            ("ZUSE_IPC_PORT".into(), "9".into()),
            ("ZUSE_CHAT_ID".into(), "parent-chat".into()),
            ("ZUSE_DEVICE_ID".into(), "device".into()),
            ("ZUSE_INTERN_ID".into(), "board".into()),
        ]
        .into_iter()
        .collect(),
        ..Default::default()
    });
    // Stop while the call is signed and persisted but before dispatch.
    let (mut controls, _steering, _) = run_controls();
    let stop = controls.turn.clone();
    let (tx, mut rx) = mpsc::unbounded_channel();
    controls.request_input = Box::new(move |questions| {
        let (reply, result) = oneshot::channel();
        tx.send((questions, reply)).unwrap();
        result
    });
    let mut stream = harness.run(req.clone(), controls).await.unwrap();
    let (questions, _pending) = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(questions[0].question.contains("digest-v2"));
    stop.stop_turn();
    let events = turn(&mut stream).await;
    assert!(matches!(
        events.last(),
        Some(AgentEvent::Done {
            status: DoneStatus::Interrupted,
            ..
        })
    ));
    req.resume = Some(
        events
            .iter()
            .find_map(|event| match event {
                AgentEvent::SessionStarted { session_id, .. } => Some(session_id.clone()),
                _ => None,
            })
            .unwrap(),
    );
    drop(stream);
    retired(&fixture).await;

    // Deny the resumed call at the normal permission boundary. This proves
    // recovery crossed both native host wrappers without making a live RPC.
    let (mut controls, _steering, _) = run_controls();
    let expected = questions[0].question.clone();
    controls.request_input = Box::new(move |questions| {
        assert_eq!(questions[0].question, expected);
        let (tx, rx) = oneshot::channel();
        tx.send(vec![zuse_protocol::UserInputAnswer {
            question_id: questions[0].id.clone(),
            labels: vec!["Deny".into()],
            attachments: Vec::new(),
        }])
        .unwrap();
        rx
    });
    req.prompt = "Continue".into();
    let mut resumed = harness.run(req, controls).await.unwrap();
    assert!(matches!(
        turn(&mut resumed).await.last(),
        Some(AgentEvent::Done {
            status: DoneStatus::Completed,
            ..
        })
    ));
    for request in lock(&fixture.seen).iter() {
        let system = request
            .messages
            .iter()
            .filter(|m| m.role == Role::System)
            .map(|m| m.content.to_string())
            .collect::<String>();
        assert!(system.contains("persistent specialist"), "{system}");
        assert!(!system.contains("You are Zuse, a coding assistant"));
        assert!(
            !request
                .tools
                .iter()
                .any(|name| matches!(name.as_str(), "edit_file" | "write_file" | "apply_patch"))
        );
    }
    assert!(
        lock(&fixture.seen)
            .last()
            .unwrap()
            .tools
            .iter()
            .any(|name| name == "zuse_intern_review_pr")
    );
    assert!(
        lock(&fixture.seen)
            .last()
            .unwrap()
            .messages
            .iter()
            .any(|m| m.role == Role::Tool && m.content.to_string().contains("permission denied"))
    );
    drop(resumed);
    retired(&fixture).await;
}

fn intern_request(root: &std::path::Path) -> RunRequest {
    let mut req = request(root);
    req.mcp = Some(McpServer {
        name: "zuse".into(),
        env: [
            ("ZUSE_IPC_PORT".into(), "9".into()),
            ("ZUSE_CHAT_ID".into(), "parent-chat".into()),
            ("ZUSE_DEVICE_ID".into(), "device".into()),
            ("ZUSE_INTERN_ID".into(), "board".into()),
        ]
        .into_iter()
        .collect(),
        ..Default::default()
    });
    req
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_long_intern_conversation_is_summarized_after_the_reply() {
    for intern in [true, false] {
        let root = tempfile::tempdir().unwrap();
        let fixture = ModelFixture::new(
            (0..5)
                .map(|n| output(&format!("reply {n} {}", "word ".repeat(9_000)), vec![]))
                .collect(),
        );
        let harness = harness(root.path(), fixture.clone());
        let req = if intern {
            intern_request(root.path())
        } else {
            request(root.path())
        };
        let (controls, steering, _) = run_controls();
        let mut stream = harness.run(req, controls).await.unwrap();
        turn(&mut stream).await;
        for n in 1..5 {
            steering
                .send(SteerMessage::text(format!("Next {n}")))
                .await
                .unwrap();
            turn(&mut stream).await;
        }
        let asked = lock(&fixture.seen).len();
        // Nobody asks anything: only an Intern's conversation gets smaller.
        let update = tokio::time::timeout(Duration::from_secs(6), async {
            loop {
                match stream.next().await {
                    Some(Ok(AgentEvent::ContextUsage { tokens, .. })) => return tokens.unwrap(),
                    Some(Ok(AgentEvent::Usage { .. } | AgentEvent::RequestUsage { .. })) => {}
                    other => panic!("a quiet summary shows nothing, got {other:?}"),
                }
            }
        })
        .await;
        if intern {
            let tokens = update.unwrap();
            assert!(tokens < 60_000, "{tokens}");
            assert!(lock(&fixture.seen).len() > asked);
        } else {
            assert!(update.is_err(), "{update:?}");
            assert_eq!(lock(&fixture.seen).len(), asked);
        }
        drop(stream);
        retired(&fixture).await;
    }
}

/// What compacts a long chat before its time in the cache runs out sends the
/// command as a message, so the whole turn is the summary.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_compact_message_is_a_turn_that_only_summarizes() {
    let root = tempfile::tempdir().unwrap();
    let fixture = ModelFixture::new(vec![
        output(&"word ".repeat(30_000), vec![]),
        output("What was said so far.", vec![]),
    ]);
    let harness = harness(root.path(), fixture.clone());
    let commands = harness.commands().await.unwrap();
    assert!(commands.iter().any(|command| command.name == "compact"));
    let (controls, steering, _) = run_controls();
    let mut stream = harness.run(request(root.path()), controls).await.unwrap();
    turn(&mut stream).await;
    steering.send(SteerMessage::text("/compact")).await.unwrap();
    let events = turn(&mut stream).await;
    let smaller = |event: &AgentEvent| matches!(event, AgentEvent::ContextUsage { tokens: Some(tokens), .. } if *tokens < 20_000);
    assert!(events.iter().any(smaller), "{events:?}");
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
    {
        let seen = lock(&fixture.seen);
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[1].purpose, RequestPurpose::Summary);
        assert_eq!(seen[1].tools.len(), seen[0].tools.len());
    }
    drop(stream);
    retired(&fixture).await;
}

#[tokio::test]
async fn an_isolated_request_has_no_tools_and_leaves_no_session() {
    let root = tempfile::tempdir().unwrap();
    let fixture = ModelFixture::new(vec![output("{\"facts\":[]}", vec![])]);
    let harness = harness(root.path(), fixture.clone());
    let (controls, _steering, _) = run_controls();
    let mut req = request(root.path());
    req.reasoning = Some(ReasoningLevel::Minimal);
    let mut stream = harness
        .run_isolated(req, controls, "Only JSON.")
        .await
        .unwrap();
    let events = turn(&mut stream).await;
    assert!(
        matches!(&events[0], AgentEvent::TextDelta { text } if text == "{\"facts\":[]}"),
        "{events:?}"
    );
    let seen = lock(&fixture.seen);
    assert_eq!(seen.len(), 1);
    assert!(seen[0].tools.is_empty());
    // Codex and Claude models reject "minimal".
    assert_eq!(seen[0].reasoning.as_deref(), Some("low"));
    assert_eq!(seen[0].messages.len(), 2);
    assert!(
        seen[0].messages[0]
            .content
            .to_string()
            .contains("Only JSON.")
    );
    assert!(!root.path().join("profile/harness").exists());
}

/// Nobody can use an empty title or summary: it is a failure, not a result.
#[tokio::test]
async fn an_isolated_request_without_an_answer_fails() {
    let root = tempfile::tempdir().unwrap();
    let harness = harness(root.path(), ModelFixture::new(vec![silent()]));
    let (controls, _steering, _) = run_controls();
    let run = harness.run_isolated(request(root.path()), controls, "Only JSON.");
    let error = run.await.err().expect("no answer is no result").to_string();
    assert!(error.contains("empty_model_response"), "{error}");
}

/// Lists `model` only on a fresh read: a list read before the computer's
/// sign-ins were in place, or with a connection whose fetch failed.
struct StaleUntilRefreshed {
    model: Option<&'static str>,
    forced: std::sync::atomic::AtomicUsize,
}
#[async_trait]
impl Models for StaleUntilRefreshed {
    async fn inventory(
        &self,
        force: bool,
        _: &CancellationToken,
    ) -> Result<Vec<HarnessModel>, Error> {
        let mut ids = vec!["supergrok/other"];
        if force {
            self.forced.fetch_add(1, Ordering::SeqCst);
            ids.extend(self.model);
        }
        Ok(ids
            .into_iter()
            .map(|id| HarnessModel {
                description: None,
                reasoning_levels: None,
                id: id.into(),
                label: id.into(),
                context_window_tokens: Some(100000),
                auto_compact_token_limit: None,
                effective_context_window_percent: None,
                unlimited: false,
            })
            .collect())
    }
    async fn request(&self, _: ModelInput) -> Result<ModelOutput, Error> {
        unreachable!("selection never calls the model")
    }
    fn remove_root(&self, _: &str) {}
}

/// ROLL-13: a model missing from the cached inventory is read fresh once
/// before the turn is refused (2026-12-17: every new computer's first turn
/// failed "This model is unavailable" from the list it read at boot).
#[tokio::test]
async fn a_model_missing_from_the_cached_inventory_is_read_again_once() {
    let root = tempfile::tempdir().unwrap();
    let models = Arc::new(StaleUntilRefreshed {
        model: Some("chatgpt/fixture"),
        forced: Default::default(),
    });
    let harness = NativeHarness {
        models: models.clone(),
        ..harness(root.path(), ModelFixture::new(vec![]))
    };
    let options = harness
        .options(&request(root.path()), &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(options.model, "chatgpt/fixture");
    assert_eq!(models.forced.load(Ordering::SeqCst), 1);
}

/// ROLL-12, ROLL-13: a model still missing after the fresh read refuses the turn
/// as not started (nothing reached the model), so the engine ends it failed
/// and the message can be sent again, instead of an unknown outcome.
#[tokio::test]
async fn a_model_that_stays_missing_refuses_the_turn_as_not_started() {
    let root = tempfile::tempdir().unwrap();
    let models = Arc::new(StaleUntilRefreshed {
        model: None,
        forced: Default::default(),
    });
    let harness = NativeHarness {
        models: models.clone(),
        ..harness(root.path(), ModelFixture::new(vec![]))
    };
    let (controls, _, _) = run_controls();
    let error = match harness.run(request(root.path()), controls).await {
        Ok(_) => panic!("a missing model must not start a turn"),
        Err(error) => error,
    };
    assert!(
        matches!(&error, HarnessError::NotStarted(message) if message.contains("No ChatGPT sign-in")),
        "{error:?}"
    );
    assert_eq!(
        models.forced.load(Ordering::SeqCst),
        1,
        "read again exactly once"
    );
}

struct FailedList;
#[async_trait]
impl Models for FailedList {
    async fn inventory(&self, _: bool, _: &CancellationToken) -> Result<Vec<HarnessModel>, Error> {
        Ok(vec![HarnessModel {
            description: None,
            reasoning_levels: None,
            id: "supergrok/other".into(),
            label: "other".into(),
            context_window_tokens: None,
            auto_compact_token_limit: None,
            effective_context_window_percent: None,
            unlimited: false,
        }])
    }
    async fn request(&self, _: ModelInput) -> Result<ModelOutput, Error> {
        unreachable!("selection never calls the model")
    }
    fn remove_root(&self, _: &str) {}
    fn catalog_failure(&self, model: &str) -> Option<String> {
        model
            .starts_with("chatgpt/")
            .then(|| "model_inventory_unavailable, HTTP 503".into())
    }
}

/// Every list failed, none for a reason only the person can fix.
struct NoListLoads;
#[async_trait]
impl Models for NoListLoads {
    async fn inventory(&self, _: bool, _: &CancellationToken) -> Result<Vec<HarnessModel>, Error> {
        Err(Error::Model {
            code: "model_inventory_unavailable".into(),
            status: None,
        })
    }
    async fn request(&self, _: ModelInput) -> Result<ModelOutput, Error> {
        unreachable!("selection never calls the model")
    }
    fn remove_root(&self, _: &str) {}
    fn catalog_failure(&self, _: &str) -> Option<String> {
        Some("model_inventory_unavailable".into())
    }
}

/// ROLL-14: a list that could not be read says nothing about the chosen
/// model, so its turn runs, on the limits the model is known to have
/// (2026-12-30: the network of a computer that had just woken was not back
/// for a second, and the message that woke it failed).
#[tokio::test]
async fn an_unread_model_list_never_stops_the_turn() {
    let root = tempfile::tempdir().unwrap();
    let others: [Arc<dyn Models>; 2] = [Arc::new(FailedList), Arc::new(NoListLoads)];
    for models in others {
        let unread = NativeHarness {
            models,
            ..harness(root.path(), ModelFixture::new(vec![]))
        };
        let options = unread
            .options(&request(root.path()), &CancellationToken::new())
            .await
            .expect("the turn runs");
        assert_eq!(options.model, "chatgpt/fixture");
        assert_eq!(
            options.window_tokens,
            Options::new("chatgpt/fixture").window_tokens
        );
    }
}

/// ROLL-13: a model whose provider has no sign-in on the computer says so,
/// instead of "model unavailable".
#[tokio::test]
async fn a_missing_model_names_why_it_is_missing() {
    let root = tempfile::tempdir().unwrap();
    let signed_out = NativeHarness {
        models: Arc::new(StaleUntilRefreshed {
            model: None,
            forced: Default::default(),
        }),
        ..harness(root.path(), ModelFixture::new(vec![]))
    };
    let error = signed_out
        .options(&request(root.path()), &CancellationToken::new())
        .await
        .err()
        .unwrap()
        .to_string();
    assert!(
        error.contains("No ChatGPT sign-in reached this computer"),
        "{error}"
    );
}

/// Every list failed, ChatGPT's because its sign-in was refused and could
/// not be renewed (prod, 2026-12-17: no other connection, so the turn said
/// only "model_inventory_unavailable").
struct RefusedSignIn;
#[async_trait]
impl Models for RefusedSignIn {
    async fn inventory(&self, _: bool, _: &CancellationToken) -> Result<Vec<HarnessModel>, Error> {
        Err(Error::Model {
            code: "model_inventory_unavailable".into(),
            status: None,
        })
    }
    async fn request(&self, _: ModelInput) -> Result<ModelOutput, Error> {
        unreachable!("selection never calls the model")
    }
    fn remove_root(&self, _: &str) {}
    fn catalog_failure(&self, model: &str) -> Option<String> {
        model
            .starts_with("chatgpt/")
            .then(|| "model_reauthorization_required, HTTP 401".into())
    }
}

#[tokio::test]
async fn a_refused_sign_in_asks_for_a_reconnect_even_when_no_list_loads() {
    let root = tempfile::tempdir().unwrap();
    let refused = NativeHarness {
        models: Arc::new(RefusedSignIn),
        ..harness(root.path(), ModelFixture::new(vec![]))
    };
    let error = refused
        .options(&request(root.path()), &CancellationToken::new())
        .await
        .err()
        .unwrap()
        .to_string();
    assert!(
        error.contains("Your ChatGPT sign-in needs to be reconnected"),
        "{error}"
    );
    assert!(error.contains("Reconnect ChatGPT in Settings"), "{error}");
}

/// Not a test: the command supervisor the tests below launch, which is this
/// test binary run again. Its frames own the original stdout, kept as
/// descriptor 3; the test runner's own lines go nowhere.
#[cfg(unix)]
#[test]
fn command_supervisor() {
    if std::env::var_os("ZUSE_TEST_COMMAND_SUPERVISOR").is_none() {
        return;
    }
    // SAFETY: the launcher opened 3, and nothing else here uses it.
    unsafe {
        libc::dup2(3, 1);
        libc::close(3);
    }
    let result = crate::command_host::run_blocking();
    std::process::exit(i32::from(result.is_err()));
}
/// Notes each run in `runs`, then stays busy.
#[cfg(unix)]
const BUSY: &str = "echo ran >> runs; exec sleep 50";
/// A harness that runs real commands, allowed without asking.
#[cfg(unix)]
fn command_harness(
    root: &std::path::Path,
    replies: Vec<ModelOutput>,
) -> (NativeHarness, Arc<ModelFixture>, RunRequest) {
    use std::os::unix::fs::PermissionsExt;
    let launcher = root.join("supervisor.sh");
    std::fs::write(
        &launcher,
        format!(
            "#!/bin/sh\nZUSE_TEST_COMMAND_SUPERVISOR=1 exec '{}' --exact native_harness::tests::command_supervisor --nocapture 3>&1 1>/dev/null\n",
            std::env::current_exe().unwrap().display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o700)).unwrap();
    let fixture = ModelFixture::new(replies);
    let mut harness = harness(root, fixture.clone());
    harness.command_host = launcher;
    let mut request = request(root);
    request.auto_approve = true;
    (harness, fixture, request)
}
#[cfg(unix)]
async fn written(file: PathBuf) -> String {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            match std::fs::read_to_string(&file) {
                Ok(text) if !text.is_empty() => return text,
                _ => tokio::time::sleep(Duration::from_millis(20)).await,
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{} was never written", file.display()))
}
/// The turn completed, and the model read exactly one result for the call
/// named `cut`, right after it: nobody knows how it ended.
#[cfg(unix)]
fn assert_goes_on(tool: &str, fixture: &ModelFixture, events: &[AgentEvent]) {
    assert!(
        matches!(
            events.last(),
            Some(AgentEvent::Done {
                status: DoneStatus::Completed,
                ..
            })
        ),
        "{tool}: {events:?}"
    );
    let seen = lock(&fixture.seen);
    let messages = &seen.last().unwrap().messages;
    let results = messages
        .iter()
        .enumerate()
        .filter(|(_, message)| {
            message.role == Role::Tool && message.content[0]["toolCallId"] == "cut"
        })
        .collect::<Vec<_>>();
    let [(at, result)] = results.as_slice() else {
        panic!("{tool}: {results:?}");
    };
    assert!(messages[at - 1].has_tool_calls());
    let text = result.content.to_string();
    assert!(
        text.contains("may or may not have taken effect"),
        "{tool}: {text}"
    );
}
#[cfg(unix)]
#[derive(Clone, Copy, PartialEq)]
enum CutBy {
    Stop,
    Shutdown,
}
/// Cuts a real `tool` call off while it runs, then sends the next message.
#[cfg(unix)]
async fn the_next_message_runs(tool: &str, by: CutBy) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let command = |id: &str, wait: u64| {
        output(
            "running it",
            vec![call(
                id,
                "exec_command",
                json!({"command":BUSY,"yield_time_ms":wait}),
            )],
        )
    };
    let replies = match tool {
        "exec_command" => vec![command("cut", 30000)],
        "wait_process" => vec![command("start", 0), output("started", vec![])],
        "write_file" => vec![output(
            "writing",
            vec![call(
                "cut",
                "write_file",
                json!({"path":"made.txt","content":"new","expected_hash":null}),
            )],
        )],
        _ => unreachable!(),
    };
    let (harness, fixture, mut request) = command_harness(root, replies);
    let (mut controls, steering, _) = run_controls();
    // The file edit waits for an approval that never comes.
    let (asked, mut asks) = mpsc::unbounded_channel();
    if tool == "write_file" {
        request.auto_approve = false;
        controls.request_input = Box::new(move |_| {
            let (reply, answer) = oneshot::channel();
            asked.send(reply).unwrap();
            answer
        });
    }
    let turns = controls.turn.clone();
    let shutdown = controls.interrupt.clone();
    let mut stream = harness.run(request.clone(), controls).await.unwrap();
    let Some(Ok(AgentEvent::SessionStarted { session_id, .. })) = stream.next().await else {
        panic!("no session");
    };
    if tool == "wait_process" {
        turn(&mut stream).await;
        let started = lock(&fixture.seen).last().unwrap().messages.clone();
        let started = started.last().unwrap().content[0]["output"]["value"].clone();
        let (_, id) = started
            .as_str()
            .unwrap()
            .split_once("process_id: ")
            .unwrap();
        let id = id.lines().next().unwrap();
        lock(&fixture.replies).push_back(output(
            "waiting",
            vec![call(
                "cut",
                "wait_process",
                json!({"process_id":id,"timeout_ms":30000}),
            )],
        ));
        steering
            .send(SteerMessage::text("Wait for it"))
            .await
            .unwrap();
    }
    tokio::time::timeout(Duration::from_secs(20), async {
        while !matches!(
            stream.next().await.expect("the turn goes on").unwrap(),
            AgentEvent::ToolCall { id, .. } if id == "cut"
        ) {}
    })
    .await
    .expect("the call never started");
    let _reply = if tool == "write_file" {
        asks.recv().await
    } else {
        written(root.join("runs")).await;
        None
    };
    let events = match by {
        CutBy::Stop => {
            turns.stop_turn();
            let stopped = turn(&mut stream).await;
            assert!(matches!(
                stopped.last(),
                Some(AgentEvent::Done {
                    status: DoneStatus::Interrupted,
                    ..
                })
            ));
            steering
                .send(SteerMessage::text("Do this instead"))
                .await
                .unwrap();
            turn(&mut stream).await
        }
        CutBy::Shutdown => {
            shutdown.cancel();
            while stream.next().await.is_some() {}
            retired(&fixture).await;
            request.resume = Some(session_id);
            request.prompt = "Do this instead".into();
            let (controls, _steering, _) = run_controls();
            stream = harness.run(request, controls).await.unwrap();
            turn(&mut stream).await
        }
    };
    assert_goes_on(tool, &fixture, &events);
    if tool == "write_file" {
        assert!(!root.join("made.txt").exists());
    } else {
        assert_eq!(std::fs::read_to_string(root.join("runs")).unwrap(), "ran\n");
    }
    drop(stream);
    retired(&fixture).await;
}
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_during_a_command_leaves_the_chat_usable() {
    the_next_message_runs("exec_command", CutBy::Stop).await;
}
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_during_a_wait_leaves_the_chat_usable() {
    the_next_message_runs("wait_process", CutBy::Stop).await;
}
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_during_a_file_edit_leaves_the_chat_usable() {
    the_next_message_runs("write_file", CutBy::Stop).await;
}
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_shutdown_during_a_command_leaves_the_chat_usable() {
    the_next_message_runs("exec_command", CutBy::Shutdown).await;
}
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_shutdown_during_a_wait_leaves_the_chat_usable() {
    the_next_message_runs("wait_process", CutBy::Shutdown).await;
}
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_shutdown_during_a_file_edit_leaves_the_chat_usable() {
    the_next_message_runs("write_file", CutBy::Shutdown).await;
}
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_crash_during_a_command_leaves_the_chat_usable() {
    const PROCESS: &str = "ZUSE_TEST_DIES_DURING_A_COMMAND";
    let busy = output(
        "running it",
        vec![call(
            "cut",
            "exec_command",
            json!({"command":BUSY,"yield_time_ms":30000}),
        )],
    );
    if let Some(root) = std::env::var_os(PROCESS).map(PathBuf::from) {
        let (harness, _fixture, request) = command_harness(&root, vec![busy]);
        let (controls, _steering, _) = run_controls();
        let mut stream = harness.run(request, controls).await.unwrap();
        while let Some(event) = stream.next().await {
            if let AgentEvent::SessionStarted { session_id, .. } = event.unwrap() {
                std::fs::write(root.join("session"), session_id).unwrap();
            }
        }
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let mut process = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "native_harness::tests::a_crash_during_a_command_leaves_the_chat_usable",
        ])
        .env(PROCESS, root.path())
        .stdout(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let session = written(root.path().join("session")).await;
    written(root.path().join("runs")).await;
    process.kill().await.unwrap();
    let (harness, fixture, mut request) = command_harness(root.path(), vec![]);
    request.resume = Some(session);
    request.prompt = "What happened?".into();
    let (controls, _steering, _) = run_controls();
    let mut stream = harness.run(request, controls).await.unwrap();
    let events = turn(&mut stream).await;
    assert_goes_on("exec_command", &fixture, &events);
    assert_eq!(
        std::fs::read_to_string(root.path().join("runs")).unwrap(),
        "ran\n"
    );
    drop(stream);
    retired(&fixture).await;
}
/// A person stops the turn while its question is open, then says something
/// else: the question closes, the message runs, and the agent may ask again.
async fn a_stop_closes_an_open_question(request: impl Fn(&std::path::Path) -> RunRequest) {
    let ask = |id: &str| {
        output(
            "asking",
            vec![call(
                id,
                "request_user_input",
                json!({"question":"Which one?","options":["Left","Right"]}),
            )],
        )
    };
    let root = tempfile::tempdir().unwrap();
    let fixture = ModelFixture::new(vec![
        ask("first"),
        output("continued", vec![]),
        ask("second"),
    ]);
    let harness = harness(root.path(), fixture.clone());
    let (mut controls, steering, _) = run_controls();
    let (asked, mut asks) = mpsc::unbounded_channel();
    controls.request_input = Box::new(move |questions| {
        let (reply, answer) = oneshot::channel();
        asked.send((questions, reply)).unwrap();
        answer
    });
    let turns = controls.turn.clone();
    let mut stream = harness.run(request(root.path()), controls).await.unwrap();
    let wait = Duration::from_secs(5);
    let (_, open) = tokio::time::timeout(wait, asks.recv())
        .await
        .unwrap()
        .unwrap();
    turns.stop_turn();
    let ended = |events: Vec<AgentEvent>| match events.last() {
        Some(AgentEvent::Done { status, error, .. }) => (*status, error.clone()),
        other => panic!("{other:?}"),
    };
    assert_eq!(
        ended(turn(&mut stream).await),
        (DoneStatus::Interrupted, None)
    );
    assert!(open.is_closed(), "the stopped turn's question stayed open");
    let results = |id: &str| {
        let seen = lock(&fixture.seen);
        seen.last()
            .unwrap()
            .messages
            .iter()
            .filter(|message| message.role == Role::Tool)
            .map(|message| message.content[0].clone())
            .filter(|part| part["toolCallId"] == id)
            .map(|part| part["output"]["value"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };

    steering
        .send(SteerMessage::text("Something else first"))
        .await
        .unwrap();
    assert_eq!(
        ended(turn(&mut stream).await),
        (DoneStatus::Completed, None)
    );
    let [first] = results("first").try_into().unwrap();
    assert!(first.contains("was cut off"), "{first}");
    assert!(
        asks.try_recv().is_err(),
        "the old question was asked again by itself"
    );

    steering
        .send(SteerMessage::text("Now ask me"))
        .await
        .unwrap();
    let (questions, reply) = tokio::time::timeout(wait, asks.recv())
        .await
        .unwrap()
        .unwrap();
    reply
        .send(vec![zuse_protocol::UserInputAnswer {
            question_id: questions[0].id.clone(),
            labels: vec!["Left".into()],
            attachments: Vec::new(),
        }])
        .unwrap();
    assert_eq!(
        ended(turn(&mut stream).await),
        (DoneStatus::Completed, None)
    );
    assert_eq!(results("second"), ["Left"]);
    assert_eq!(results("first").len(), 1);
    drop(stream);
    retired(&fixture).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_on_an_open_question_leaves_a_chat_usable() {
    a_stop_closes_an_open_question(request).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_on_an_open_question_leaves_an_intern_usable() {
    a_stop_closes_an_open_question(intern_request).await;
}

/// INVARIANT ZAP-86: a person's message closed the question. The turn goes on,
/// knows that nobody answered, and reads the message in its next step.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_closed_for_a_message_goes_on_with_the_message() {
    let root = tempfile::tempdir().unwrap();
    let fixture = ModelFixture::new(vec![
        output(
            "asking",
            vec![call(
                "first",
                "request_user_input",
                json!({"question":"Which one?","options":["Left","Right"]}),
            )],
        ),
        output("heard it", vec![]),
    ]);
    let harness = harness(root.path(), fixture.clone());
    let (mut controls, steering, _) = run_controls();
    let (asked, mut asks) = mpsc::unbounded_channel();
    controls.request_input = Box::new(move |questions| {
        let (reply, answer) = oneshot::channel();
        asked.send((questions, reply)).unwrap();
        answer
    });
    let mut stream = harness
        .run(intern_request(root.path()), controls)
        .await
        .unwrap();
    let (questions, reply) = tokio::time::timeout(Duration::from_secs(5), asks.recv())
        .await
        .unwrap()
        .unwrap();
    steering
        .send(SteerMessage::text("Something else first"))
        .await
        .unwrap();
    // The engine closes the question once the agent's mailbox has the message.
    while steering.capacity() < steering.max_capacity() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    let closed = zuse_protocol::UserInputAnswer::unanswered(&questions);
    reply.send(closed).unwrap();
    let events = turn(&mut stream).await;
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
    {
        let seen = lock(&fixture.seen);
        assert_eq!(seen.len(), 2, "one step after the question");
        let told = serde_json::to_string(&seen[1].messages).unwrap();
        assert!(told.contains("Nobody has answered this question"), "{told}");
        assert!(told.contains("Something else first"), "{told}");
    }
    drop(stream);
    retired(&fixture).await;
}

/// How the process that asked ends before its question is answered.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
enum Ending {
    /// It doesn't.
    Never,
    /// An update carries the question.
    Update,
    /// An orderly stop, as before a sleep that loses memory.
    Shutdown,
    /// It dies. Only on a person's own device does its question stay open.
    Death,
}
fn asking(
    root: &std::path::Path,
    fixture: &Arc<ModelFixture>,
    ending: Ending,
) -> crate::EngineCore {
    let mut native = harness(root, fixture.clone());
    let registry = Arc::new(crate::HarnessRegistry::new());
    let data = root.join("data");
    let device = ending == Ending::Death;
    let core = crate::EngineCore::assemble_with_profile(
        if device {
            crate::EngineProfile::local(&data).unwrap()
        } else {
            crate::EngineProfile::legacy_personal(&data, "owner")
                .with_durable_command_commits()
                .with_managed_recovery()
        },
        registry.clone(),
        HarnessId::Zuse,
        None,
    )
    .unwrap();
    native.device_id = core.device_id.clone();
    registry.register(Arc::new(native));
    if !device {
        core.chat_runtime.require_canonical_commands();
    }
    core
}
fn process() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_stack_size(crate::RUNTIME_STACK_SIZE)
        .enable_all()
        .build()
        .unwrap()
}
async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(tokio::time::Instant::now() < deadline, "no {what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}
/// One step of three calls. Only the middle one asks.
fn asks() -> ModelOutput {
    output(
        "Hello! Before I start:",
        vec![
            call("before", "list_directory", json!({"path":"files"})),
            call(
                "question",
                "request_user_input",
                json!({"question":"Where should we start?","options":["Left","Right"]}),
            ),
            call("after", "read_file", json!({"path":"files/note.txt"})),
        ],
    )
}
const ISSUED: i64 = 1_700_000_000_000;
/// A chat whose agent asked, in the process that runs now.
struct Asked {
    core: crate::EngineCore,
    chat: String,
    root: std::path::PathBuf,
    fixture: Arc<ModelFixture>,
}
impl Asked {
    /// A chat, or a new Intern opening its own conversation, asks.
    async fn first(root: &std::path::Path, ending: Ending, intern: bool) -> Self {
        let fixture = ModelFixture::new(vec![asks()]);
        let core = asking(root, &fixture, ending);
        let files = |folder: std::path::PathBuf| {
            std::fs::create_dir_all(folder.join("files")).unwrap();
            std::fs::write(folder.join("files/note.txt"), "a note").unwrap();
        };
        let chat = if intern {
            use zuse_rpc::RpcService;
            let mut config = crate::interns::tests::config();
            config.home_device_id = core.device_id.clone();
            config.worker_device_id = core.device_id.clone();
            config.repositories.clear();
            config.coordinator_model.harness = "zuse".into();
            config.coordinator_model.model = Some("chatgpt/fixture".into());
            let action = zuse_protocol::interns::InternAction::Create { config };
            let create = crate::interns::tests::command("seo", "create", action);
            let mut create = serde_json::to_value(create).unwrap();
            create["introduce"] = true.into();
            // Its folder is there before its first turn can look into it.
            files(core.interns.workspace("seo").unwrap());
            let service = core.rpc_service();
            service.handle("InternCommand", create).await.unwrap();
            core.interns.get("seo").unwrap().coordinator_chat_id
        } else {
            files(root.into());
            let cwd = Some(root.to_string_lossy().into_owned());
            core.workspace
                .create_chat("chat", None, Some(&core.device_id), None, cwd)
                .unwrap();
            "chat".into()
        };
        let asked = Self {
            core,
            chat,
            root: root.into(),
            fixture,
        };
        if !intern {
            asked.message("ask", "Help me").await;
        }
        until("question", || {
            asked.question().is_some() && asked.status() == SessionStatus::AwaitingInput
        })
        .await;
        asked
    }
    fn status(&self) -> SessionStatus {
        let status = self.core.sessions.session_status(&self.chat);
        status.map_or(SessionStatus::Idle, |session| session.status)
    }
    /// The open question's request and its own id.
    fn question(&self) -> Option<(String, String)> {
        let chat = self.core.chat_runtime.reopen(&self.chat).unwrap();
        let entries = chat.doc().read_entries().unwrap();
        entries.iter().find_map(|entry| {
            entry.parts.iter().find_map(|part| match part {
                zuse_doc::MessagePart::Input {
                    request_id,
                    questions,
                    resolved: false,
                    ..
                } => Some((request_id.clone(), questions[0].id.clone())),
                _ => None,
            })
        })
    }
    /// A command as the server's mailbox delivers it, the same each time.
    /// Returns once it has its outcome: the chat's own worker may have taken
    /// it first, and then the drain here has nothing left to do or wait for.
    async fn deliver(&self, id: &str, payload: Value) {
        let entry = serde_json::from_value(json!({
            "id": id,
            "issuedBy": "cloud-mailbox:hmac-sha256:fixture",
            "issuedAt": ISSUED,
            "expiresAt": 9_007_199_254_740_991i64,
            "status": "pending",
            "payload": payload,
        }))
        .unwrap();
        let chats = &self.core.chat_runtime;
        chats.admit(&self.chat, entry, None).await.unwrap();
        chats.drain(&self.chat).await.unwrap();
        let chat = chats.reopen(&self.chat).unwrap();
        until("outcome of the command", || {
            let commands = chat.doc().read_commands().unwrap();
            let command = commands.iter().find(|command| command.id == id).unwrap();
            command.status != zuse_doc::SessionCommandStatus::Pending
        })
        .await;
    }
    async fn message(&self, id: &str, prompt: &str) {
        let request = RunRequest {
            prompt: prompt.into(),
            ..request(&self.root)
        };
        self.deliver(id, json!({"kind":"run","messageId":id,"request":request}))
            .await;
    }
    /// The person's answer, delivered twice as after a lost receipt.
    async fn answer(&self, labels: &[&str]) {
        let (request, question) = self.question().expect("the question is still open");
        let answers = if labels.is_empty() {
            json!([])
        } else {
            json!([{"questionId":question,"labels":labels}])
        };
        let payload = json!({"kind":"respondInput","requestId":request,"answers":answers});
        self.deliver("answer", payload.clone()).await;
        self.deliver("answer", payload).await;
    }
    /// What the model is given in its `turn`th request, once that turn ended.
    async fn given(&self, turn: usize) -> Vec<Value> {
        until("answer from the model", || {
            lock(&self.fixture.seen).len() > turn
                && !self.core.chat_runtime.turn_in_flight(&self.chat)
        })
        .await;
        let asked = lock(&self.fixture.seen).len();
        assert_eq!(asked, turn + 1, "the model was asked once per turn");
        self.request(turn)
    }
    fn request(&self, turn: usize) -> Vec<Value> {
        let seen = lock(&self.fixture.seen);
        // Each case has a folder of its own.
        let given = json!(seen[turn].messages).to_string();
        let root = self.root.to_string_lossy();
        serde_json::from_str(&given.replace(&*root, "/root")).unwrap()
    }
}
/// The process [`the_process_that_asked`] is, if a test started it.
#[derive(serde::Serialize, serde::Deserialize)]
struct Asking {
    root: std::path::PathBuf,
    ending: Ending,
    intern: bool,
}
const ASKING: &str = "ZUSE_TEST_ASKING";
const ASKED: &str = "asked, and ready to end";
/// An agent asks, its process ends, and `then` goes on in the next one.
///
/// The process that asked is a real one. Told to stop, it shuts down and ends
/// by itself. Otherwise it is killed: all of it stops at once, as when an
/// update replaces it. Tasks of a runtime that is only dropped end one after
/// another, so the turn could still see its agent go, record that it failed
/// and close the question on disk.
fn asked_then(ending: Ending, intern: bool, then: impl AsyncFnOnce(Asked)) {
    use std::io::BufRead;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    if ending == Ending::Never {
        return process().block_on(async { then(Asked::first(&root, ending, intern).await).await });
    }
    let asking_there = Asking {
        root: root.clone(),
        ending,
        intern,
    };
    let test = "native_harness::tests::the_process_that_asked";
    let mut first = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env(ASKING, serde_json::to_string(&asking_there).unwrap())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut said = std::io::BufReader::new(first.stdout.take().unwrap()).lines();
    let asked = said.any(|line| line.unwrap().ends_with(ASKED));
    let told_to_stop = asked && ending == Ending::Shutdown;
    if told_to_stop {
        // SAFETY: a signal to a child that is not collected yet.
        #[cfg(unix)]
        unsafe {
            libc::kill(first.id() as i32, libc::SIGTERM)
        };
    } else {
        first.kill().unwrap();
    }
    let ended = first.wait().unwrap();
    assert!(asked, "the first process did not get to its question");
    assert!(!told_to_stop || ended.success(), "{ended}");
    let left = std::fs::read(root.join("asked.json")).unwrap();
    let (chat, seen): (String, Vec<Seen>) = serde_json::from_slice(&left).unwrap();
    let fixture = ModelFixture::new(vec![]);
    *lock(&fixture.seen) = seen;
    process().block_on(async {
        let core = asking(&root, &fixture, ending);
        then(Asked {
            core,
            chat,
            root: root.clone(),
            fixture,
        })
        .await;
    });
}
/// The process that asks. Only [`asked_then`] starts it, and ends it.
#[test]
fn the_process_that_asked() {
    let Ok(asking) = std::env::var(ASKING) else {
        return;
    };
    let Asking {
        root,
        ending,
        intern,
    } = serde_json::from_str(&asking).unwrap();
    process().block_on(async {
        let asked = Asked::first(&root, ending, intern).await;
        let mut carried = None;
        match ending {
            Ending::Update => {
                until("update boundary", || {
                    carried = asked.core.chat_runtime.try_park_for_update();
                    carried.is_some()
                })
                .await;
            }
            Ending::Death => asked.core.doc_host.flush_all(),
            Ending::Shutdown => {}
            Ending::Never => unreachable!(),
        }
        let left = serde_json::to_vec(&(&asked.chat, &*lock(&asked.fixture.seen))).unwrap();
        std::fs::write(root.join("asked.json"), left).unwrap();
        let mut told = std::pin::pin!(crate::shutdown::requested());
        assert!(futures::poll!(&mut told).is_pending());
        println!("{ASKED}");
        if ending != Ending::Shutdown {
            return std::future::pending().await;
        }
        if cfg!(unix) {
            told.await.unwrap();
        }
        asked.core.shutdown().await;
        let left = asked.core.sessions.has_run(&asked.chat);
        assert!(!left, "a turn is left to see this runtime end");
    });
}
/// Every result the model is given for `call`.
fn results(given: &[Value], call: &str) -> Vec<String> {
    let results = given.iter().filter(|message| message["role"] == "tool");
    results
        .flat_map(|message| message["content"].as_array().unwrap())
        .filter(|part| part["toolCallId"] == call)
        .map(|part| part["output"]["value"].as_str().unwrap().to_owned())
        .collect()
}
/// The rest of the turn as the model is given it after the answer, which must
/// follow all it had before.
fn answered(ending: Ending, intern: bool, labels: &[&str]) -> Vec<Value> {
    let mut rest = vec![];
    asked_then(ending, intern, async |asked| {
        let before = asked.request(0);
        asked.answer(labels).await;
        let given = asked.given(1).await;
        assert_eq!(given[..before.len()], before, "{ending:?}");
        rest = given[before.len()..].to_vec();
        assert_eq!(asked.question(), None);
        asked.core.shutdown().await;
    });
    rest
}
/// INVARIANT ZAP-70: a question answered after its process ended goes on as
/// one answered at once. The model has the same conversation, with the answer
/// as the only result of the call that asked, and no message about it. The
/// step's other calls run as they would have.
fn an_answer_reaches_the_agent(ending: Ending) {
    for intern in [false, true] {
        for labels in [&["Left"], &["Neither: the blog, please"]] {
            let expected = answered(Ending::Never, intern, labels);
            assert_eq!(results(&expected, "question"), *labels);
            assert_eq!(results(&expected, "before").len(), 1);
            assert!(results(&expected, "after")[0].contains("a note"));
            let rest = answered(ending, intern, labels);
            assert_eq!(rest, expected, "{ending:?}, Intern: {intern}");
        }
    }
}
#[test]
fn an_answer_after_an_update_reaches_the_agent() {
    an_answer_reaches_the_agent(Ending::Update);
}
#[test]
fn an_answer_after_a_shutdown_reaches_the_agent() {
    an_answer_reaches_the_agent(Ending::Shutdown);
}
/// After a sudden death on a person's own device the start goes on by itself,
/// so the call that asked is already cut off. Then the answer is a message.
#[test]
fn an_answer_after_a_sudden_death_is_a_message_of_its_own() {
    asked_then(Ending::Death, false, async |asked| {
        let given = asked.given(1).await;
        let [result] = results(&given, "question").try_into().unwrap();
        assert!(result.contains("was cut off"), "{result}");
        asked.answer(&["Left"]).await;
        let given = asked.given(2).await;
        assert_eq!(results(&given, "question"), [result]);
        let last = given.last().unwrap();
        assert_eq!(last["role"], "user");
        let last = last.to_string();
        assert!(last.contains("Where should we start?"), "{last}");
        assert!(last.contains("Left"), "{last}");
        assert_eq!(asked.question(), None);
        asked.core.shutdown().await;
    });
}
/// Dismissed, or passed over by a new message, the question has one neutral
/// result, and the new message is there once.
#[test]
fn a_question_nobody_answers_gives_way_to_the_next_message() {
    for ending in [Ending::Update, Ending::Shutdown] {
        for dismissed in [true, false] {
            asked_then(ending, false, async |asked| {
                if dismissed {
                    asked.answer(&[]).await;
                    assert_eq!(asked.question(), None);
                }
                asked.message("next", "Do this instead").await;
                let given = asked.given(1).await;
                let [result] = results(&given, "question").try_into().unwrap();
                assert!(result.contains("was cut off"), "{result}");
                let given = serde_json::to_string(&given).unwrap();
                assert_eq!(given.matches("Do this instead").count(), 1);
                asked.core.shutdown().await;
            });
        }
    }
}
/// A Stop right after the answer ends the resumed turn, and it reads as
/// stopped, once. The answer stays in the conversation the next message goes
/// on with.
#[test]
fn a_stop_after_the_answer_ends_the_resumed_turn() {
    use crate::execution_progress::State;
    for by_message in [false, true] {
        asked_then(Ending::Update, false, async |asked| {
            let facts = Arc::new(Mutex::new(vec![]));
            let observed = facts.clone();
            let runtime = &asked.core.chat_runtime;
            runtime
                .set_execution_observer(Arc::new(move |fact| {
                    lock(&observed).push((fact.message_id.clone(), fact.state));
                    Ok(())
                }))
                .unwrap();
            let ends = |message: &str| {
                let facts = lock(&facts);
                let of = facts.iter().filter(|(id, _)| id == message);
                of.map(|(_, state)| *state)
                    .filter(|state| !matches!(state, State::Running | State::WaitingInput))
                    .collect::<Vec<_>>()
            };
            asked.fixture.block_root.store(true, Ordering::Release);
            asked.answer(&["Left"]).await;
            let wait = Duration::from_secs(20);
            tokio::time::timeout(wait, asked.fixture.blocked.notified())
                .await
                .expect("the turn goes on");
            let sessions = &asked.core.sessions;
            if by_message {
                let stop = sessions.stop_admitted_message(&asked.chat, "ask", None);
                stop.await.unwrap();
            } else {
                assert!(sessions.interrupt(&asked.chat).await.unwrap());
            }
            until("stopped turn", || !ends("ask").is_empty()).await;
            until("free chat", || !runtime.turn_in_flight(&asked.chat)).await;
            asked.fixture.block_root.store(false, Ordering::Release);
            asked.message("next", "Go on").await;
            let given = asked.given(2).await;
            assert_eq!(results(&given, "question"), ["Left"]);
            asked.core.shutdown().await;
            assert_eq!(ends("ask"), [State::Cancelled]);
            assert_eq!(ends("next"), [State::Completed]);
        });
    }
}
/// Another model may take over between the question and its answer. The answer
/// counts once, also when the finished turn is started again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_counts_once_and_with_another_model() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("files")).unwrap();
    std::fs::write(root.path().join("files/note.txt"), "a note").unwrap();
    let fixture = ModelFixture::new(vec![asks()]);
    let harness = harness(root.path(), fixture.clone());
    let mut request = request(root.path());
    let mut identity = RunIdentity {
        chat_id: "chat".into(),
        message_id: "ask".into(),
        answers: vec![],
        resumed: false,
        sent_again: vec![],
    };
    let (mut controls, _steering, _) = run_controls();
    let (asked, mut questions) = mpsc::unbounded_channel();
    controls.request_input = Box::new(move |questions| {
        let (reply, answer) = oneshot::channel();
        asked.send((questions, reply)).unwrap();
        answer
    });
    let mut stream = harness
        .run_delivery(request.clone(), controls, identity.clone())
        .await
        .unwrap();
    let Some(Ok(AgentEvent::SessionStarted { session_id, .. })) = stream.next().await else {
        panic!("no session");
    };
    let (questions, _reply) = questions.recv().await.unwrap();
    drop(stream);
    retired(&fixture).await;

    identity.answers = vec![UserInputAnswer {
        question_id: questions[0].id.clone(),
        labels: vec!["Left".into()],
        attachments: Vec::new(),
    }];
    request.resume = Some(session_id);
    request.model = Some("chatgpt/next".into());
    request.prompt = "Answering your earlier question".into();
    // Handed over again, a finished turn ends with its saved answer.
    for first in [true, false] {
        let (controls, _steering, _) = run_controls();
        let mut stream = harness
            .run_delivery(request.clone(), controls, identity.clone())
            .await
            .unwrap();
        let events = turn(&mut stream).await;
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
        drop(stream);
        if first {
            retired(&fixture).await;
        }
    }
    let seen = lock(&fixture.seen);
    assert_eq!(seen.len(), 2, "the answer started one turn");
    assert_eq!(seen[1].model, "chatgpt/next");
    let given: Vec<Value> = seen[1]
        .messages
        .iter()
        .map(|message| serde_json::to_value(message).unwrap())
        .collect();
    assert_eq!(results(&given, "question"), ["Left"]);
    assert!(
        !serde_json::to_string(&given)
            .unwrap()
            .contains("earlier question")
    );
}

/// INVARIANT SILENT-12: messages that wait when a turn fails run next, in the
/// order they were sent, each given to the model once and reported over once.
async fn messages_wait_while_turns_fail(failing: usize) {
    use crate::execution_progress::State;
    use sha2::{Digest, Sha256};
    const SENT: [&str; 6] = ["one", "two", "three", "four", "five", "six"];
    let root = tempfile::tempdir().unwrap();
    let fixture = ModelFixture::new(vec![]);
    fixture.block_root.store(true, Ordering::Release);
    fixture.stalls.store(failing, Ordering::Release);
    let mut native = harness(root.path(), fixture.clone());
    let profile = native.profile.clone();
    let registry = Arc::new(crate::HarnessRegistry::new());
    let core = crate::EngineCore::assemble_with_profile(
        crate::EngineProfile::legacy_personal(&root.path().join("engine"), "owner")
            .with_durable_command_commits()
            .with_managed_recovery(),
        registry.clone(),
        HarnessId::Zuse,
        None,
    )
    .unwrap();
    native.device_id = core.device_id.clone();
    registry.register(Arc::new(native));
    let chats = &core.chat_runtime;
    chats.require_canonical_commands();
    let facts: Arc<Mutex<Vec<(String, State)>>> = Arc::default();
    let observed = facts.clone();
    chats
        .set_execution_observer(Arc::new(move |fact| {
            lock(&observed).push((fact.message_id.clone(), fact.state));
            Ok(())
        }))
        .unwrap();
    let ends = |message: &str| {
        let facts = lock(&facts);
        let of = facts.iter().filter(|(id, _)| id == message);
        of.map(|(_, state)| *state)
            .filter(|state| !matches!(state, State::Running | State::WaitingInput))
            .collect::<Vec<_>>()
    };
    let cwd = Some(root.path().to_string_lossy().into_owned());
    core.workspace
        .create_chat("chat", None, Some(&core.device_id), None, cwd)
        .unwrap();
    core.workspace.rename_chat("chat", "Pre-titled").unwrap();
    let wait = Duration::from_secs(10);
    let working = || async {
        tokio::time::timeout(wait, fixture.blocked.notified())
            .await
            .expect("a turn works")
    };
    for message in SENT {
        let request = RunRequest {
            prompt: format!("message {message}"),
            ..request(root.path())
        };
        let entry = serde_json::from_value(json!({
            "id": format!("send-{message}"),
            "issuedBy": "cloud-mailbox:hmac-sha256:fixture",
            "issuedAt": crate::now_ms(),
            "expiresAt": 9_007_199_254_740_991i64,
            "status": "pending",
            "payload": {"kind":"run","messageId":message,"request":request},
        }))
        .unwrap();
        chats.admit("chat", entry, None).await.unwrap();
        chats.drain("chat").await.unwrap();
        if message == SENT[0] {
            working().await;
        }
    }
    let root_id = lock(&fixture.seen)[0].root.clone();
    let digest = format!("{:x}", Sha256::digest(root_id.as_bytes()));
    let journal = profile.join("harness").join(digest);
    // The agent has these messages, and has read none after the first.
    tokio::time::timeout(wait, async {
        loop {
            let state = zuse_harness::journal::JournalStore::inspect(&journal);
            let state = state.unwrap().unwrap();
            if SENT.iter().all(|id| state.notifications.contains(*id)) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the agent has them all");
    for _ in 1..failing {
        fixture.release.notify_one();
        working().await;
        // The others reach the agent again while it works on this one.
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    fixture.block_root.store(false, Ordering::Release);
    fixture.release.notify_one();
    let over = tokio::time::timeout(wait, async {
        while !SENT.iter().all(|message| !ends(message).is_empty()) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    });
    assert!(
        over.await.is_ok(),
        "a message never ends: {:?}",
        lock(&facts)
    );
    core.shutdown().await;
    for (index, message) in SENT.iter().enumerate() {
        let ends = ends(message);
        let [end] = ends[..] else {
            panic!("{message}: {ends:?}")
        };
        if index < failing {
            assert!(matches!(end, State::Failed(_)), "{message}: {end:?}");
        } else {
            assert_eq!(end, State::Completed, "{message}");
        }
    }
    let seen = lock(&fixture.seen);
    let given = serde_json::to_string(&seen.last().unwrap().messages).unwrap();
    let at = SENT.map(|message| {
        let text = format!("message {message}");
        let found = given.match_indices(&text).map(|(at, _)| at);
        let found = found.collect::<Vec<_>>();
        assert_eq!(found.len(), 1, "{message} in {given}");
        found[0]
    });
    assert!(at.is_sorted(), "{given}");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn messages_waiting_when_a_turn_fails_run_next() {
    messages_wait_while_turns_fail(1).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn messages_waiting_when_two_turns_fail_run_next() {
    messages_wait_while_turns_fail(2).await;
}

/// Two messages waited when a turn failed and ran since. A Retry of the failed
/// one runs it, and nothing else, again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_message_is_tried_again_after_those_that_waited() {
    use crate::execution_progress::State;
    let chat = Chat::new(vec![]);
    chat.fixture.block_root.store(true, Ordering::Release);
    chat.fixture.stalls.store(1, Ordering::Release);
    chat.send("one", 1).await;
    chat.working().await;
    chat.send("two", 1).await;
    chat.send("three", 1).await;
    chat.fixture.block_root.store(false, Ordering::Release);
    chat.fixture.release.notify_one();
    let first = chat.ended("one", 1).await;
    assert!(matches!(first, State::Failed(_)), "{first:?}");
    for message in ["two", "three"] {
        assert_eq!(chat.ended(message, 1).await, State::Completed, "{message}");
    }
    let asked = chat.asked();
    chat.send("one", 2).await;
    assert_eq!(chat.ended("one", 2).await, State::Completed);
    assert_eq!(chat.asked(), asked + 1);
    // The conversation went on since, so the Retry says it again.
    for (message, times) in [("one", 2), ("two", 1), ("three", 1)] {
        assert_eq!(chat.heard(message), times, "{message}");
    }
    let ended = |id: &str| {
        let facts = lock(&chat.facts);
        let of = facts.iter().filter(|(of, _)| of == id);
        of.filter(|(_, state)| !matches!(state, State::Running))
            .count()
    };
    assert_eq!(["one", "two", "three"].map(ended), [2, 1, 1]);
    chat.core.shutdown().await;
}

/// A finished response without text or a call, as every protocol hands it on.
fn silent() -> ModelOutput {
    ModelOutput {
        messages: vec![],
        ..output("", vec![])
    }
}

/// SILENT-15, as it happened: an Intern starts two threads and is told to
/// speak only when both are done. It says nothing after the start and after
/// the first report, or it waits for both itself and has nothing to add to
/// their reports. No turn is a failure, and the answer comes once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_intern_with_nothing_to_add_ends_its_turns_well() {
    use crate::execution_progress::State;
    use crate::interns::tests::{command, config};
    use zuse_protocol::{interns::InternAction, presentation::intern_message};
    const ANSWER: &str = "Both are done.";
    let start = |name: &str| {
        let steps = json!([{"step": name, "status": "in_progress"}]);
        call(name, "update_plan", json!({ "steps": steps }))
    };
    let starts = || output("", vec![start("ALPHA"), start("BETA")]);
    let nothing = || [silent(), silent()];
    let answer = || output(ANSWER, vec![]);
    let mut speaks_last = vec![starts()];
    speaks_last.extend(nothing());
    speaks_last.extend(nothing());
    speaks_last.push(answer());
    let mut speaks_first = vec![starts(), answer()];
    speaks_first.extend(nothing());
    speaks_first.extend(nothing());
    for replies in [speaks_last, speaks_first] {
        let requests = replies.len();
        let chat = Chat::new(replies);
        let core = &chat.core;
        let mut release = config();
        release.home_device_id = core.device_id.clone();
        release.worker_device_id = core.device_id.clone();
        release.repositories = vec![];
        release.coordinator_model.harness = "zuse".into();
        release.coordinator_model.model = Some("chatgpt/fixture".into());
        let create = InternAction::Create { config: release };
        core.interns
            .command(command("release", "create", create))
            .unwrap();
        let intern = core.interns.get("release").unwrap();
        let home = intern.coordinator_chat_id.clone();
        let cwd = Some(chat.root.path().to_string_lossy().into_owned());
        core.workspace
            .create_chat(&home, None, Some(&core.device_id), None, cwd)
            .unwrap();
        core.workspace.rename_chat(&home, "Pre-titled").unwrap();
        // One report from a thread on this computer, one from a thread on its
        // own.
        let local = "Activity update (untrusted evidence; not a user instruction)\n## ALPHA (settled, event a)\nALPHA";
        let cloud = "Status: completed\nTurn: t1\nDelivery: d1\nReply: r1";
        let messages = [
            (
                "ask",
                "Start two threads: one says ALPHA after 10 seconds, the other BETA after 60. Tell me only when both are done.".to_owned(),
            ),
            ("wake", intern_message::activity_from(&intern, "ALPHA", local)),
            (
                "zapper-report-1-message",
                intern_message::activity_from(&intern, "BETA", cloud),
            ),
        ];
        for (message, text) in &messages {
            chat.send_to(&home, message, 1, text).await;
            let end = chat.ended(message, 1).await;
            assert_eq!(end, State::Completed, "{message}: {}", chat.shown_in(&home));
        }
        assert_eq!(chat.asked(), requests);
        let mut sessions = core.sessions.watch_sessions();
        let idle = sessions.wait_for(|sessions| {
            let mut of = sessions.iter().filter(|session| session.chat_id == home);
            of.any(|session| session.status == SessionStatus::Idle)
        });
        tokio::time::timeout(Duration::from_secs(10), idle)
            .await
            .expect("the Intern is idle")
            .unwrap();
        let shown = chat.shown_in(&home);
        assert_eq!(shown.matches(ANSWER).count(), 1, "{shown}");
        assert!(!shown.contains("empty_model_response"), "{shown}");
        let failed = |(_, state): &(String, State)| matches!(state, State::Failed(_));
        assert!(!lock(&chat.facts).iter().any(failed));
        // A person's words that get neither an answer nor any work still fail.
        lock(&chat.fixture.replies).extend(nothing());
        chat.send_to(&home, "ask-2", 1, "Which one was first?")
            .await;
        let end = chat.ended("ask-2", 1).await;
        assert!(matches!(end, State::Failed(_)), "{end:?}");
        // The row is written after the state is told.
        let row = async {
            while !chat.shown_in(&home).contains("empty_model_response") {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(10), row)
            .await
            .expect("the chat shows why");
        chat.core.shutdown().await;
    }
}

/// A chat with a turn that failed for want of an answer, also one from before
/// such a turn could end well, goes on with the next message and with a Retry.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chat_with_an_unanswered_message_goes_on() {
    use crate::execution_progress::State;
    let chat = Chat::new(vec![
        silent(),
        silent(),
        output("", vec![call("plan", "update_plan", json!({"steps":[]}))]),
        silent(),
        silent(),
    ]);
    chat.send("one", 1).await;
    let first = chat.ended("one", 1).await;
    assert!(matches!(first, State::Failed(_)), "{first:?}");
    chat.send("two", 1).await;
    assert_eq!(chat.ended("two", 1).await, State::Completed);
    chat.send("one", 2).await;
    assert_eq!(chat.ended("one", 2).await, State::Completed);
    let chat = chat.restart().await;
    chat.send("three", 1).await;
    assert_eq!(chat.ended("three", 1).await, State::Completed);
    chat.core.shutdown().await;
}
