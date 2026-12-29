use super::*;
use serde_json::{Value, json};

async fn value(rpc: &EngineRpc, method: &str, params: Value) -> Value {
    match rpc.handle(method, params).await.unwrap() {
        RpcReply::Value(value) => value,
        _ => panic!("expected a unary checkpoint reply"),
    }
}

#[tokio::test]
async fn checkpoint_rpc_transfers_a_conversation_without_admitting_execution() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("repository");
    std::fs::create_dir(&root).unwrap();
    for args in [
        vec!["init", "-b", "main"],
        vec!["config", "user.name", "Test"],
        vec!["config", "user.email", "test@example.invalid"],
    ] {
        assert!(
            std::process::Command::new("git")
                .current_dir(&root)
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    std::fs::write(root.join("work.txt"), "local work\n").unwrap();
    for args in [vec!["add", "."], vec!["commit", "-m", "Initial state"]] {
        assert!(
            std::process::Command::new("git")
                .current_dir(&root)
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    let assemble = |name| {
        crate::EngineCore::assemble_with_profile(
            crate::EngineProfile::local(&temporary.path().join(name)).unwrap(),
            std::sync::Arc::new(HarnessRegistry::new()),
            HarnessId::Mock,
            None,
        )
        .unwrap()
    };
    let local = assemble("local");
    let cloud = assemble("cloud");
    local
        .workspace
        .create_chat(
            "source",
            None,
            Some(&local.device_id),
            None,
            Some(root.to_string_lossy().into_owned()),
        )
        .unwrap();
    local
        .workspace
        .set_chat_harness_session("source", "local-runtime-id", root.to_str().unwrap());
    local
        .doc_host
        .open("source")
        .unwrap()
        .doc()
        .push_message(&zuse_doc::SessionMessageEntry {
            id: "message".into(),
            role: zuse_doc::MessageRole::User,
            parts: vec![MessagePart::Text {
                id: "text".into(),
                text: "Continue the work".into(),
            }],
            created_at: 0,
            device_id: local.device_id.clone(),
            status: Some(zuse_doc::MessageStatus::Complete),
            continuation_of: None,
            duration_ms: None,
        })
        .unwrap();
    let source = local.rpc_service();
    let destination = cloud.rpc_service();
    let exported = value(&source, wire::EXPORT, json!({"chatId":"source"})).await;
    let chunk = value(
        &source,
        methods::READ_ATTACHMENT_CHUNK,
        json!({"path":exported["path"],"offset":0}),
    )
    .await;
    assert_eq!(chunk["done"], true);
    value(
        &destination,
        methods::UPLOAD_CHUNK,
        json!({"uploadId":"checkpoint-fixture","data":chunk["data"],"seq":0}),
    )
    .await;
    let upload = value(
        &destination,
        methods::UPLOAD_COMMIT,
        json!({"uploadId":"checkpoint-fixture","fileName":"checkpoint.zip"}),
    )
    .await;
    let request =
        json!({"requestId":"transfer-1","uploadPath":upload["path"],"sha256":exported["sha256"]});
    let receipt = value(&destination, wire::STAGE, request.clone()).await;
    assert_eq!(receipt["destinationDeviceId"], cloud.device_id);
    assert_eq!(value(&destination, wire::STAGE, request).await, receipt);
    let staged = cloud.repos.data_dir().join("task-checkpoints/transfer-1");
    assert_eq!(
        std::fs::read(staged.join("checkout/work.txt")).unwrap(),
        b"local work\n"
    );
    let manifest: Value =
        serde_json::from_slice(&std::fs::read(staged.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(manifest["conversation"]["messages"][0]["id"], "message");
    assert!(!manifest.to_string().contains("local-runtime-id"));
    assert!(cloud.workspace.read_chats().unwrap().is_empty());
    assert!(!cloud.sessions.any_active());
    assert!(!local.workspace.chat("source").unwrap().unwrap().archived);
    local
        .workspace
        .set_chat_host("source", "another-device")
        .unwrap();
    assert!(
        source
            .handle(wire::EXPORT, json!({"chatId":"source"}))
            .await
            .is_err()
    );
    cloud.sessions.shutdown().await;
    local.sessions.shutdown().await;
}

/// A local engine with one Git-backed chat holding `entries`.
struct Source {
    _temporary: tempfile::TempDir,
    core: crate::EngineCore,
}

fn source_with(
    entries: impl FnOnce(&crate::EngineCore) -> Vec<zuse_doc::SessionMessageEntry>,
) -> Source {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("repository");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("work.txt"), "local work\n").unwrap();
    for args in [
        vec!["init", "-b", "main"],
        vec!["add", "."],
        vec![
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-m",
            "Initial state",
        ],
    ] {
        let status = std::process::Command::new("git")
            .current_dir(&root)
            .args(args)
            .status()
            .unwrap();
        assert!(status.success());
    }
    let core = crate::EngineCore::assemble_with_profile(
        crate::EngineProfile::local(&temporary.path().join("local")).unwrap(),
        std::sync::Arc::new(HarnessRegistry::new()),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    core.workspace
        .create_chat(
            "source",
            None,
            Some(&core.device_id),
            None,
            Some(root.to_string_lossy().into_owned()),
        )
        .unwrap();
    let doc = core.doc_host.open("source").unwrap();
    for entry in entries(&core) {
        doc.doc().push_message(&entry).unwrap();
    }
    Source {
        _temporary: temporary,
        core,
    }
}

fn entry(
    core: &crate::EngineCore,
    id: &str,
    role: zuse_doc::MessageRole,
    parts: Vec<MessagePart>,
) -> zuse_doc::SessionMessageEntry {
    zuse_doc::SessionMessageEntry {
        id: id.into(),
        role,
        parts,
        created_at: 0,
        device_id: core.device_id.clone(),
        status: Some(zuse_doc::MessageStatus::Complete),
        continuation_of: None,
        duration_ms: None,
    }
}

fn tool(
    id: &str,
    output_ref: Option<String>,
    diff_ref: Option<String>,
    subagent_ref: Option<String>,
) -> MessagePart {
    MessagePart::Tool {
        id: id.into(),
        call: zuse_protocol::ToolCall::Exec {
            command: "cargo test".into(),
        },
        is_error: false,
        resolved: true,
        output: Some("ok".into()),
        diff: None,
        output_ref,
        output_bytes: None,
        computer_label: None,
        diff_ref,
        diff_stats: None,
        subagent_ref,
        subagent_status: None,
        subagent_tail: None,
    }
}

async fn export_error(source: &Source) -> String {
    match source
        .core
        .rpc_service()
        .handle(wire::EXPORT, json!({"chatId":"source"}))
        .await
    {
        Err(RpcError::Failed(message)) => message,
        Err(other) => panic!("unexpected error {other}"),
        Ok(_) => panic!("export should be refused"),
    }
}

fn exported_manifest(reply: Value) -> Value {
    let bytes = std::fs::read(reply["path"].as_str().unwrap()).unwrap();
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    serde_json::from_reader(archive.by_name("manifest.json").unwrap()).unwrap()
}

#[tokio::test]
async fn checkpoint_carries_full_tool_results_saved_on_this_computer() {
    let long_output = "line of build output\n".repeat(10_000);
    let source = source_with(|core| {
        let payload = zuse_doc::SidecarPayload {
            part_id: "tool-1".into(),
            output: Some(long_output.clone()),
            diff: None,
        };
        let (output_ref, diff_ref) = core
            .doc_host
            .persist_tool_sidecar("source", "reply", &payload)
            .unwrap();
        vec![entry(
            core,
            "reply",
            zuse_doc::MessageRole::Assistant,
            vec![tool("tool-1", output_ref, diff_ref, None)],
        )]
    });
    let reply = value(
        &source.core.rpc_service(),
        wire::EXPORT,
        json!({"chatId":"source"}),
    )
    .await;
    let conversation = &exported_manifest(reply)["conversation"];
    let reference = conversation["messages"][0]["parts"][0]["outputRef"]
        .as_str()
        .unwrap();
    assert_eq!(conversation["toolOutputs"][reference], long_output.as_str());
    source.core.sessions.shutdown().await;
}

#[tokio::test]
async fn attached_images_and_files_are_refused_instead_of_exporting_local_paths() {
    let source = source_with(|core| {
        let text = format!(
            "Look at these\n\n{}\n- /home/me/.zuse/uploads/ab12-shot.png\n- /home/me/.zuse/uploads/cd34-notes.txt",
            crate::doc_host::ATTACHMENT_PROMPT_HEADER
        );
        vec![entry(
            core,
            "ask",
            zuse_doc::MessageRole::User,
            vec![MessagePart::Text {
                id: "t0".into(),
                text,
            }],
        )]
    });
    assert_eq!(
        export_error(&source).await,
        "Checkpoint handoff does not support chats with attached images or files yet."
    );
    source.core.sessions.shutdown().await;
}

#[tokio::test]
async fn a_move_to_a_device_carries_the_whole_transcript_and_the_checkout() {
    let source = source_with(|core| {
        vec![
            entry(
                core,
                "ask",
                zuse_doc::MessageRole::User,
                vec![
                    MessagePart::Text {
                        id: "t0".into(),
                        text: "Fix the layout".into(),
                    },
                    MessagePart::Image {
                        id: "i0".into(),
                        path: "/home/zuse/.zuse-data/uploads/shot.png".into(),
                        name: "shot.png".into(),
                        mime_type: "image/png".into(),
                    },
                ],
            ),
            entry(
                core,
                "reply",
                zuse_doc::MessageRole::Assistant,
                vec![
                    tool("spawn", None, None, Some("source--sub--1".into())),
                    tool("missing", Some("source/elsewhere".into()), None, None),
                ],
            ),
        ]
    });
    let root = std::path::PathBuf::from(
        source
            .core
            .workspace
            .chat("source")
            .unwrap()
            .unwrap()
            .cwd
            .unwrap(),
    );
    std::fs::write(root.join("work.txt"), "unstaged\n").unwrap();
    std::fs::write(root.join("new.txt"), "untracked\n").unwrap();
    let rpc = source.core.rpc_service();
    let capture = rpc
        .capture_chat_handoff("source", HandoffTurn::default())
        .await
        .unwrap();
    let opened = zuse_handoff::v2::open(
        capture.checkpoint.file.path(),
        &capture.checkpoint.sha256,
        &source._temporary.path().join("scratch"),
    )
    .unwrap();
    let conversation = &opened.manifest.conversation;
    assert_eq!(conversation["version"], 2);
    assert_eq!(conversation["sourceChatId"], "source");
    let parts = &conversation["messages"][0]["parts"];
    assert_eq!(parts[1]["text"], "[Image: shot.png]");
    assert!(conversation["messages"][1]["parts"][0]["subagentRef"].is_null());
    assert!(conversation["harnessSession"].is_null());
    assert_eq!(opened.manifest.moved.unstaged, ["work.txt"]);
    assert_eq!(opened.manifest.moved.untracked, ["new.txt"]);
    // The source checkout is untouched.
    assert_eq!(std::fs::read(root.join("work.txt")).unwrap(), b"unstaged\n");
    source.core.sessions.shutdown().await;
}

/// A turn that streams a little, optionally asks a question, then runs until
/// it is stopped.
struct Hang {
    ask: bool,
}

#[async_trait::async_trait]
impl zuse_providers::Harness for Hang {
    fn id(&self) -> HarnessId {
        HarnessId::Mock
    }
    fn display_name(&self) -> &str {
        "Running turn fixture"
    }
    fn supports_steering(&self) -> bool {
        false
    }
    fn steering_mode(&self) -> zuse_protocol::SteeringMode {
        zuse_protocol::SteeringMode::TurnBoundary
    }
    fn reasoning_levels(&self) -> &[zuse_protocol::ReasoningLevel] {
        &[]
    }
    async fn models(&self) -> Result<Vec<zuse_protocol::Model>, zuse_providers::HarnessError> {
        Ok(vec![])
    }
    async fn run(
        &self,
        _: zuse_protocol::RunRequest,
        controls: zuse_providers::RunControls,
    ) -> Result<
        futures::stream::BoxStream<'static, Result<AgentEvent, zuse_providers::HarnessError>>,
        zuse_providers::HarnessError,
    > {
        use futures::StreamExt as _;
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let ask = self.ask;
        let stop = controls.interrupt.clone();
        let request_input = controls.request_input;
        tokio::spawn(async move {
            let _ = tx.send(AgentEvent::TextDelta {
                text: "Partial work before the move".into(),
            });
            if ask {
                let question = zuse_protocol::UserInputQuestion {
                    approval_prompt: None,
                    approval: None,
                    id: "q".into(),
                    header: "Approve".into(),
                    question: "Run the migration?".into(),
                    options: vec!["Yes".into(), "No".into()],
                    prefill: None,
                    multiline: false,
                    multi_select: false,
                    takes_files: false,
                };
                let answer = request_input(vec![question]);
                tokio::select! {
                    _ = answer => {}
                    _ = stop.cancelled() => {}
                }
            }
            stop.cancelled().await;
            let _ = tx.send(AgentEvent::Done {
                status: zuse_protocol::DoneStatus::Interrupted,
                result: None,
                error: None,
                session_id: None,
            });
        });
        Ok(futures::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|event| (Ok(event), rx))
        })
        .boxed())
    }
}

fn git_repository(root: &std::path::Path) {
    std::fs::create_dir_all(root).unwrap();
    std::fs::write(root.join("work.txt"), "local work\n").unwrap();
    for args in [
        vec!["init", "-b", "main"],
        vec!["add", "."],
        vec![
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "commit",
            "-m",
            "Initial state",
        ],
    ] {
        let status = std::process::Command::new("git")
            .current_dir(root)
            .args(args)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
    }
}

/// A computer with the chat to hand off ("source", in `repository`) and
/// another chat ("other", in `other_folder`), whose turns run until stopped.
struct Computer {
    temporary: tempfile::TempDir,
    core: crate::EngineCore,
}

fn computer(ask: bool, other_folder: &str) -> Computer {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("repository");
    git_repository(&root);
    git_repository(&temporary.path().join("elsewhere"));
    let registry = std::sync::Arc::new(HarnessRegistry::new());
    registry.register(std::sync::Arc::new(Hang { ask }));
    let core = crate::EngineCore::assemble_with_profile(
        crate::EngineProfile::local(&temporary.path().join("local")).unwrap(),
        registry,
        HarnessId::Mock,
        None,
    )
    .unwrap();
    for (id, folder) in [
        ("source", root.clone()),
        ("other", temporary.path().join(other_folder)),
    ] {
        std::fs::create_dir_all(&folder).unwrap();
        core.workspace
            .create_chat(
                id,
                None,
                Some(&core.device_id),
                None,
                Some(folder.to_string_lossy().into_owned()),
            )
            .unwrap();
    }
    core.workspace.rename_chat("other", "Fix login").unwrap();
    Computer { temporary, core }
}

impl Computer {
    async fn start_turn(&self, chat: &str) {
        let cwd = self
            .core
            .workspace
            .chat(chat)
            .unwrap()
            .unwrap()
            .cwd
            .unwrap();
        let request: zuse_protocol::RunRequest = serde_json::from_value(json!({
            "prompt": "Do the work",
            "model": null,
            "reasoning": null,
            "cwd": cwd,
            "sandbox": "workspace-write",
            "resume": null,
        }))
        .unwrap();
        self.core
            .sessions
            .dispatch(chat, HarnessId::Mock, request, Some(format!("{chat}-ask")))
            .await
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !self.core.sessions.turn_in_flight(chat) {
            assert!(
                std::time::Instant::now() < deadline,
                "the turn never started"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }

    async fn wait_for(&self, chat: &str, status: zuse_protocol::SessionStatus) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while self.core.sessions.session_status(chat).map(|s| s.status) != Some(status) {
            assert!(
                std::time::Instant::now() < deadline,
                "never reached {status:?}"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }

    async fn export(&self) -> Result<Value, String> {
        match self
            .core
            .rpc_service()
            .handle(wire::EXPORT, json!({"chatId":"source"}))
            .await
        {
            Ok(RpcReply::Value(value)) => Ok(value),
            Ok(_) => panic!("expected a unary checkpoint reply"),
            Err(RpcError::Failed(message)) => Err(message),
            Err(other) => panic!("unexpected error {other}"),
        }
    }

    async fn shutdown(self) {
        let _ = self.core.sessions.interrupt("other").await;
        self.core.sessions.shutdown().await;
        drop(self.temporary);
    }
}

#[tokio::test]
async fn a_chat_running_in_another_folder_does_not_hold_a_handoff_back() {
    let computer = computer(false, "elsewhere");
    computer.start_turn("other").await;
    let manifest = exported_manifest(computer.export().await.unwrap());
    assert_eq!(manifest["conversation"]["interrupted"], false);
    // The other chat was never touched.
    assert!(computer.core.sessions.turn_in_flight("other"));
    computer.shutdown().await;
}

#[tokio::test]
async fn a_chat_running_in_the_same_folder_is_named_and_holds_the_handoff_back() {
    // Its folder is inside the source's worktree.
    let computer = computer(false, "repository/web");
    computer.start_turn("other").await;
    assert_eq!(
        computer.export().await.unwrap_err(),
        "“Fix login” is working in the same folder."
    );
    assert!(computer.core.sessions.turn_in_flight("other"));
    // The capture path for a move to a device refuses the same way.
    let error = match computer
        .core
        .rpc_service()
        .capture_chat_handoff("source", HandoffTurn::default())
        .await
    {
        Err(RpcError::Failed(message)) => message,
        _ => panic!("capture should be refused"),
    };
    assert_eq!(error, same_folder("Fix login"));
    computer.shutdown().await;
}

#[tokio::test]
async fn a_running_chat_is_stopped_then_captured_with_its_queue() {
    let computer = computer(false, "elsewhere");
    computer.start_turn("source").await;
    computer.start_turn("other").await;
    let doc = computer.core.doc_host.open("source").unwrap();
    // The turn has streamed part of its reply.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !serde_json::to_string(&doc.doc().read_entries().unwrap())
        .unwrap()
        .contains("Partial work before the move")
    {
        assert!(std::time::Instant::now() < deadline, "no partial reply");
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let mut queued = zuse_doc::QueuedMessage::new("q1", "Then update the docs", "device");
    queued.issued_at = 42;
    doc.doc().push_queued(&queued).unwrap();

    let manifest = exported_manifest(computer.export().await.unwrap());
    let conversation = &manifest["conversation"];
    assert_eq!(conversation["interrupted"], true);
    assert_eq!(conversation["approvalCancelled"], false);
    assert_eq!(conversation["queued"][0]["id"], "q1");
    assert_eq!(conversation["queued"][0]["text"], "Then update the docs");
    // The partial reply the stop cut short is in the checkpoint.
    let text = conversation["messages"].to_string();
    assert!(text.contains("Partial work before the move"), "{text}");
    // The source stopped as with Stop: idle, queue kept and paused.
    assert!(!computer.core.sessions.turn_in_flight("source"));
    assert!(doc.queue_paused());
    assert_eq!(doc.doc().read_queue().unwrap().len(), 1);
    // Only this chat stopped.
    assert!(computer.core.sessions.turn_in_flight("other"));
    computer.shutdown().await;
}

#[tokio::test]
async fn a_pending_approval_is_cancelled_by_the_handoff() {
    let computer = computer(true, "elsewhere");
    computer.start_turn("source").await;
    computer
        .wait_for("source", zuse_protocol::SessionStatus::AwaitingInput)
        .await;
    let manifest = exported_manifest(computer.export().await.unwrap());
    assert_eq!(manifest["conversation"]["interrupted"], true);
    assert_eq!(manifest["conversation"]["approvalCancelled"], true);
    assert!(!computer.core.sessions.turn_in_flight("source"));
    computer.shutdown().await;
}

#[tokio::test]
async fn a_move_capture_waits_for_its_own_turn_to_stop() {
    let computer = computer(false, "elsewhere");
    computer.start_turn("source").await;
    let rpc = computer.core.rpc_service();
    assert!(matches!(
        rpc.capture_chat_handoff("source", HandoffTurn::default()).await,
        Err(RpcError::Failed(reason)) if reason == CHAT_RUNNING
    ));
    computer.core.sessions.interrupt("source").await.unwrap();
    let turn = HandoffTurn {
        interrupted: true,
        approval_cancelled: false,
    };
    let capture = rpc.capture_chat_handoff("source", turn).await.unwrap();
    let opened = zuse_handoff::v2::open(
        capture.checkpoint.file.path(),
        &capture.checkpoint.sha256,
        &computer.temporary.path().join("scratch"),
    )
    .unwrap();
    assert_eq!(opened.manifest.conversation["interrupted"], true);
    computer.shutdown().await;
}
