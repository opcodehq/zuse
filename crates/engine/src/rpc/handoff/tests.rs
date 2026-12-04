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
