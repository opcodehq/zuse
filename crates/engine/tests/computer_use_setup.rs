#![cfg(unix)]
//! The complete settings RPC path, with a fake readiness executable and no OS input.
use serde_json::json;
use std::{os::unix::fs::PermissionsExt, sync::Arc};
use zuse_protocol::methods;
use zuse_rpc::RpcService;

#[tokio::test]
async fn setup_does_not_enable_chats_and_disabling_revokes_saved_access() {
    let root = tempfile::tempdir().unwrap();
    let runtime = root.path().join("cu-fixture");
    std::fs::write(&runtime, r#"#!/bin/sh
if [ "$1" = doctor ]; then
  printf '%s\n' '{"ready":true,"nativeDriver":{"executable":true},"status":{"permissions":{"displayReady":true,"isolated":true,"accessibility":true,"screenRecording":true,"inputMonitoring":true,"inputListener":true}}}'
  exit 0
fi
exit 90
"#).unwrap();
    std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o700)).unwrap();
    let core = zuse_engine::EngineCore::assemble(
        root.path(),
        Arc::new(zuse_engine::default_registry()),
        zuse_protocol::HarnessId::Codex,
        None,
    )
    .unwrap();
    core.workspace
        .create_chat("setup-chat", None, Some(&core.device_id), None, None)
        .unwrap();
    let rpc = core.rpc_service();
    rpc.handle(
        methods::COMPUTER_USE_SETUP,
        json!({"executable":runtime,"enabled":true}),
    )
    .await
    .unwrap();
    // Setup grants no chat authority, even for a Full access agent.
    let off = rpc
        .handle(
            methods::DESKTOP_TOOL,
            json!({"chatId":"setup-chat","name":"desktop_status","arguments":{}}),
        )
        .await;
    assert!(
        off.err()
            .expect("desktop access must be refused")
            .to_string()
            .contains("off for this chat")
    );
    rpc.handle(
        methods::DESKTOP_ACCESS,
        json!({"chatId":"setup-chat","mode":"chat"}),
    )
    .await
    .unwrap();
    let saved: Vec<String> = serde_json::from_slice(
        &std::fs::read(root.path().join("harness/desktop-access.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(saved, ["setup-chat"]);
    rpc.handle(methods::COMPUTER_USE_SETUP, json!({"enabled":false}))
        .await
        .unwrap();
    let saved: Vec<String> = serde_json::from_slice(
        &std::fs::read(root.path().join("harness/desktop-access.json")).unwrap(),
    )
    .unwrap();
    assert!(saved.is_empty());
    assert!(
        rpc.handle(
            methods::DESKTOP_ACCESS,
            json!({"chatId":"setup-chat","mode":"chat"})
        )
        .await
        .is_err()
    );
}
