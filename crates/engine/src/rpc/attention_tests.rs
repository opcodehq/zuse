//! Attention through the engine's public surface: conditional mutations,
//! target validation, accepted-human reopen versus automatic traffic, captain
//! stability and cleanup.
use super::*;
use crate::{EngineCore, EngineProfile};
use serde_json::json;

async fn call(
    service: &EngineRpc,
    method: &str,
    params: serde_json::Value,
) -> Result<serde_json::Value, RpcError> {
    match service.handle(method, params).await? {
        RpcReply::Value(v) => Ok(v),
        _ => panic!("expected a unary reply"),
    }
}

fn change(
    target: serde_json::Value,
    policy: serde_json::Value,
    expected: Option<&str>,
) -> serde_json::Value {
    json!({"op":"changeAttention","change":{"target":target,"policy":policy,"expectedChangeId":expected}})
}

#[tokio::test]
async fn agent_session_credentials_cannot_change_attention() {
    let dir = tempfile::tempdir().unwrap();
    let profile = EngineProfile::local(dir.path()).unwrap();
    let store_root = profile.store_root().to_path_buf();
    let core = EngineCore::assemble_with_profile(
        profile,
        std::sync::Arc::new(HarnessRegistry::new()),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    core.workspace
        .create_space(
            "repo",
            &core.device_id,
            dir.path().to_str().unwrap(),
            None,
            false,
        )
        .unwrap();
    let service = core.rpc_service();
    call(
        &service,
        "Mutate",
        json!({"op":"createChat","chatId":"root","deviceId":core.device_id,"spaceId":"repo"}),
    )
    .await
    .unwrap();
    let mutation = change(
        json!({"kind":"thread","threadId":"root"}),
        json!({"mode":"settled","changeId":"g"}),
        None,
    );
    for op in [mutation.clone()] {
        let grant = core.zappers.grant("root");
        let denied = call(
            &service,
            zuse_protocol::control::CALL,
            json!({"token":grant,"method":"Mutate","params":op}),
        )
        .await;
        assert!(denied.is_err());
    }
    assert!(
        core.workspace
            .sidebar_preferences_snapshot()
            .attention
            .is_empty()
    );
    // The user's own control credential may.
    let token = std::fs::read_to_string(store_root.join("zappers/control-token")).unwrap();
    call(
        &service,
        zuse_protocol::control::CALL,
        json!({"token":token,"method":"Mutate","params":mutation}),
    )
    .await
    .unwrap();
    assert_eq!(
        core.workspace
            .sidebar_preferences_snapshot()
            .attention
            .len(),
        1
    );
    let info = call(
        &service,
        zuse_protocol::control::CALL,
        json!({"token":token,"method":"ControlInfo"}),
    )
    .await
    .unwrap();
    assert!(
        info["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c == zuse_protocol::attention::CAPABILITY)
    );
    assert!(info["schemas"]["AttentionChange"].is_object());
    assert!(
        info["methods"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m == methods::WATCH_SIDEBAR_PREFERENCES)
    );
    core.shutdown().await;
}
