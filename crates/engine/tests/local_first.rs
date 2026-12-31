//! Local-first startup: a signed-out engine opens the local workspace, with no
//! development identity and no network, however it was started.

use zuse_engine::{Engine, EngineConfig, EngineInfo, EngineProfile, HarnessId, WorkspaceScope};
use zuse_rpc::{memory_client, methods};

fn config(data_dir: &std::path::Path, workos_client_id: Option<&str>) -> EngineConfig {
    EngineConfig {
        data_dir: data_dir.to_path_buf(),
        edge_url: "http://127.0.0.1:1".into(),
        edge_token: None,
        ipc_port: 0,
        default_harness: HarnessId::Mock,
        org_id: None,
        workos_client_id: workos_client_id.map(str::to_string),
    }
}

#[tokio::test]
async fn signed_out_boot_serves_the_local_workspace_without_dev_identity() {
    // The desktop app and `zuse serve` boot the same way, with or without a
    // development identity client configured.
    for client in [Some("client_test"), None] {
        let dir = tempfile::tempdir().unwrap();
        let config = config(dir.path(), client);
        let auth = Engine::build_auth(&config).await;
        let profile = Engine::resolve_profile(&config).unwrap();
        assert_eq!(
            profile.store_root(),
            dir.path().join("workspaces/local/local")
        );
        let runtime = Engine::assemble_runtime(&config, auth, profile)
            .await
            .unwrap();
        let client = memory_client(runtime.core().rpc_service());
        let info: EngineInfo = client
            .call_as(methods::ENGINE_INFO, serde_json::json!({}))
            .await
            .unwrap();
        assert_eq!(info.workspace_scope, WorkspaceScope::Local);
        assert!(
            client
                .call(methods::LIST_HARNESSES, serde_json::json!({}))
                .await
                .unwrap()
                .as_array()
                .is_some_and(|items| !items.is_empty())
        );
        assert!(dir.path().join("workspaces/local/local").is_dir());
        assert!(!dir.path().join("orgs/dev-org/dev-user").exists());
        assert!(!dir.path().join("profiles/local").exists());
        assert!(runtime.core().links().is_none(), "no edge device room");
        runtime.shutdown().await;
    }
}

/// SKEW-18: an app up to 0.31.0 locks an open chat when its computer comes
/// back from an update with another list of features.
#[tokio::test]
async fn a_cloud_computer_leaves_out_the_lead() {
    let dir = tempfile::tempdir().unwrap();
    let config = config(dir.path(), Some("client_test"));
    let mut lists = Vec::new();
    for cloud in [false, true] {
        let mut profile = EngineProfile::hosted(dir.path(), "workspace", "member");
        if cloud {
            profile = profile.with_managed_recovery();
        }
        let auth = Engine::build_auth(&config).await;
        let runtime = Engine::assemble_runtime(&config, auth, profile)
            .await
            .unwrap();
        let info: EngineInfo = memory_client(runtime.core().rpc_service())
            .call_as(methods::ENGINE_INFO, serde_json::json!({}))
            .await
            .unwrap();
        lists.push(info);
        runtime.shutdown().await;
    }
    let lead = zuse_protocol::lead::CAPABILITY;
    assert!(lists[0].supports(lead));
    assert!(!lists[1].supports(lead));
    assert_eq!(lists[0].capabilities.len(), lists[1].capabilities.len() + 1);
}

#[tokio::test]
async fn retired_sign_in_methods_are_not_served() {
    let dir = tempfile::tempdir().unwrap();
    let config = config(dir.path(), Some("client_test"));
    let auth = Engine::build_auth(&config).await;
    let profile = Engine::resolve_profile(&config).unwrap();
    let runtime = Engine::assemble_runtime(&config, auth, profile)
        .await
        .unwrap();
    let client = memory_client(runtime.core().rpc_service());
    for method in [
        methods::SIGN_IN,
        methods::SIGN_IN_HEADLESS,
        methods::LIST_ORGS,
        methods::CREATE_ORG,
    ] {
        assert!(
            client.call(method, serde_json::json!({})).await.is_err(),
            "{method} belongs to the retired second sign-in"
        );
    }
    runtime.shutdown().await;
}
