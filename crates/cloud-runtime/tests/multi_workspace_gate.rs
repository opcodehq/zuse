#![cfg(feature = "engine")]
//! Multi-workspace integration gate (Workstream 1): verifies that core
//! cloud-runtime behaviors (EngineCore assembly, CanonicalTaskRpc execution
//! blocking vs allowed interactive calls) hold identically across both
//! 1-member (`legacy_personal`) and multi-member (`organization:*`) workspaces.

use serde_json::json;
use std::sync::Arc;
use zuse_cloud_runtime::rpc_guard::CanonicalTaskRpc;
use zuse_engine::{EngineCore, EngineProfile, HarnessRegistry};
use zuse_protocol::{HarnessId, methods};
use zuse_rpc::RpcReply;

async fn build_engine(root: &std::path::Path, owner: &str) -> Arc<EngineCore> {
    let profile = if let Some(org_id) = owner.strip_prefix("organization:") {
        EngineProfile::hosted(root, org_id, "member-1")
    } else {
        EngineProfile::legacy_personal(root, owner)
    };
    Arc::new(
        EngineCore::assemble_with_profile(
            profile
                .with_durable_command_commits()
                .with_managed_recovery(),
            Arc::new(HarnessRegistry::new()),
            HarnessId::Mock,
            None,
        )
        .unwrap(),
    )
}

#[tokio::test]
async fn canonical_task_guard_blocks_execution_and_allows_reads_for_personal_and_team() {
    for owner in ["owner-personal", "organization:org-team-1"] {
        let dir = tempfile::tempdir().unwrap();
        let engine = build_engine(dir.path(), owner).await;
        let guarded = CanonicalTaskRpc::new(engine.rpc_service());

        // Guest execution RPCs must be refused on both personal and team workspaces.
        let blocked = guarded
            .handle(
                methods::QUEUE_COMMAND,
                json!({"chatId": "c1", "command": {"type": "run", "prompt": "hi"}}),
            )
            .await;
        match blocked {
            Err(err) => assert!(
                err.to_string()
                    .contains("cloud_server_command_admission_required"),
                "unexpected error for {owner}: {err}"
            ),
            Ok(_) => panic!("QUEUE_COMMAND must be blocked by CanonicalTaskRpc for {owner}"),
        }

        let blocked_queue = guarded
            .handle(
                methods::QUEUE_MESSAGE,
                json!({"chatId": "c1", "text": "queued"}),
            )
            .await;
        assert!(
            blocked_queue.is_err(),
            "QUEUE_MESSAGE must be blocked for {owner}"
        );

        // Read/info RPCs must succeed on both personal and team workspaces.
        let reply = guarded
            .handle(methods::ENGINE_INFO, json!({}))
            .await
            .expect("ENGINE_INFO must succeed through CanonicalTaskRpc");
        match reply {
            RpcReply::Value(info) => assert!(
                info.is_object(),
                "ENGINE_INFO must return object for {owner}"
            ),
            _ => panic!("expected RpcReply::Value for ENGINE_INFO on {owner}"),
        }
    }
}
