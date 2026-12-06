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
async fn tool_results_missing_on_this_computer_are_refused_by_name() {
    let source = source_with(|core| {
        vec![entry(
            core,
            "reply",
            zuse_doc::MessageRole::Assistant,
            vec![tool("tool-1", Some("source/elsewhere".into()), None, None)],
        )]
    });
    assert_eq!(
        export_error(&source).await,
        "Some tool results in this chat are not saved on this computer, so it can't be prepared for handoff."
    );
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
async fn subagent_transcripts_are_refused_by_name() {
    let source = source_with(|core| {
        vec![entry(
            core,
            "reply",
            zuse_doc::MessageRole::Assistant,
            vec![tool("spawn", None, None, Some("source--sub--1".into()))],
        )]
    });
    assert_eq!(
        export_error(&source).await,
        "Checkpoint handoff does not support chats with subagents yet."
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
    let capture = rpc.capture_chat_handoff("source").await.unwrap();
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
