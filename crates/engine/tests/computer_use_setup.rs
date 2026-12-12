#![cfg(unix)]
//! The complete settings RPC path, with a fake readiness executable and no OS input.
use serde_json::json;
use std::{os::unix::fs::PermissionsExt, sync::Arc};
use zuse_protocol::methods;
use zuse_rpc::RpcService;

#[tokio::test]
async fn one_switch_covers_every_chat() {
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
    for chat in ["first", "second"] {
        core.workspace
            .create_chat(chat, None, Some(&core.device_id), None, None)
            .unwrap();
    }
    let rpc = core.rpc_service();
    let refusal = async |chat: &str| {
        rpc.handle(
            methods::DESKTOP_TOOL,
            // Arguments are the agent's: they can never turn access on.
            json!({"chatId":chat,"name":"desktop_status","arguments":{},"enabled":true}),
        )
        .await
        .err()
        .expect("no turn is running")
        .to_string()
    };
    for (change, off) in [
        (None, true),
        (Some(json!({"executable":runtime,"enabled":true})), false),
        (Some(json!({"enabled":false})), true),
        (Some(json!({"enabled":true})), false),
    ] {
        if let Some(change) = change {
            rpc.handle(methods::COMPUTER_USE_SETUP, change)
                .await
                .unwrap();
        }
        for chat in ["first", "second"] {
            let refusal = refusal(chat).await;
            // Past the switch, a call still needs the agent's own live turn.
            let expected = if off {
                "Computer use is off"
            } else {
                "require an active agent turn"
            };
            assert!(refusal.contains(expected), "{chat}: {refusal}");
        }
    }
    assert!(!root.path().join("harness/desktop-access.json").exists());
}
