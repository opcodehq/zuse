//! Real broker, engine-owned connector and concurrent encrypted clients.
use serde_json::{Value, json};
use std::sync::Arc;
use zuse_engine::{EngineCore, HarnessRegistry};
use zuse_protocol::HarnessId;
use zuse_rpc::{RpcClient, methods};

async fn status(client: &RpcClient) -> Value {
    client
        .call(methods::RELAY_ACCESS_STATUS, json!({}))
        .await
        .unwrap()
}
#[tokio::test]
async fn relay_controls_reject_foreign_targets_and_invalid_configuration_without_admission() {
    let root = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble(
        root.path(),
        Arc::new(HarnessRegistry::new()),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    let client = zuse_rpc::memory_client(core.rpc_service());
    for method in [
        methods::RELAY_ACCESS_STATUS,
        methods::START_RELAY_ACCESS,
        methods::RESUME_RELAY_ACCESS,
        methods::SET_RELAY_AUTO_START,
        methods::STOP_RELAY_ACCESS,
    ] {
        assert!(
            client
                .call(method, json!({"targetDeviceId":"foreign"}))
                .await
                .is_err()
        );
    }
    for params in [
        json!({"origin":"http://untrusted.example","hostTokenFile":"/missing"}),
        json!({"origin":"https://relay.example","hostTokenFile":"/missing"}),
        json!({"origin":"https://relay.example","hostTokenFile":"/missing","token":"must-not-be-accepted"}),
    ] {
        assert!(
            client
                .call(methods::START_RELAY_ACCESS, params)
                .await
                .is_err()
        );
    }
    assert_eq!(status(&client).await["running"], false);
    core.shutdown().await;
}
