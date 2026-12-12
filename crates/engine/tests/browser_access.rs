//! Real engine RPC owns a listener without extending the engine owner's lifetime.
use serde_json::json;
use std::sync::Arc;
use zuse_engine::{EngineCore, EngineProfile, HarnessRegistry};
use zuse_protocol::HarnessId;
use zuse_rpc::methods;
fn assets(root: &std::path::Path) -> std::path::PathBuf {
    let assets = root.join("web");
    std::fs::create_dir_all(&assets).unwrap();
    std::fs::write(assets.join("index.html"), "<title>Zuse test client</title>").unwrap();
    assets
}
#[tokio::test]
async fn invalid_access_settings_and_foreign_profile_targets_do_not_open_a_listener() {
    let root = tempfile::tempdir().unwrap();
    let core = EngineCore::assemble_with_profile(
        EngineProfile::local(root.path()).unwrap(),
        Arc::new(HarnessRegistry::new()),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    let client = zuse_rpc::memory_client(core.rpc_service());
    let assets = assets(root.path());
    for params in [
        json!({"listen":"0.0.0.0:0","assets":assets}),
        json!({"listen":"127.0.0.1:0","publicOrigin":"http://engine.example","assets":assets}),
        json!({"listen":"127.0.0.1:0","tlsCert":"missing.pem","assets":assets}),
        json!({"listen":"127.0.0.1:0","assets":root.path().join("missing")}),
        json!({"listen":"127.0.0.1:0","assets":assets,"targetDeviceId":"another-host"}),
    ] {
        assert!(
            client
                .call(methods::START_BROWSER_ACCESS, params)
                .await
                .is_err()
        );
        assert_eq!(
            client
                .call(methods::BROWSER_ACCESS_STATUS, json!({}))
                .await
                .unwrap()["running"],
            false
        );
    }
    core.shutdown().await;
}
