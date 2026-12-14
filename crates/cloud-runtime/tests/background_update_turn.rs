#![cfg(feature = "engine")]
//! Exercise a real engine turn while the per-wake status request is stalled.
use axum::{Json, Router, routing::post};
use serde_json::json;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use zuse_cloud_runtime::Authority;
use zuse_doc::{SessionCommandEntry, SessionCommandStatus};
use zuse_engine::{EngineCore, EngineProfile, HarnessRegistry};
use zuse_protocol::{AgentEvent, DoneStatus, HarnessId, cloud::CloudRuntimeBootstrap};
use zuse_rpc::RpcService;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_message_on_wake_completes_while_pending_update_check_is_stalled() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let entered = Arc::new(AtomicBool::new(false));
    let seen = entered.clone();
    let server = tokio::spawn(async move {
        axum::serve(
            listener,
            Router::new().route(
                "/v1/cloud/workspaces/workspace/runtime/updates",
                post(move || {
                    let seen = seen.clone();
                    async move {
                        seen.store(true, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_secs(30)).await;
                        Json(json!({"runtime":{"directive":null},"harness":{"directives":[]}}))
                    }
                }),
            ),
        )
        .await
        .unwrap()
    });
    let authority = Authority::new(&origin).unwrap();
    authority.enable_combined_updates(None);
    let boot:CloudRuntimeBootstrap=serde_json::from_value(json!({"workspaceId":"workspace","zuseAccountId":"account","chatId":"chat","initialSessionId":"session","runtimeCredential":"test","runtimeGeneration":1,"gatewayEpoch":1,"runtimeCredentialExpiresAt":9_007_199_254_740_991i64,"gatewayUrl":"wss://test.invalid","gatewayProtocol":"test","sealedTranscriptKey":"synthetic"})).unwrap();
    let check = tokio::spawn(async move { authority.runtime_update(&boot).await });
    while !entered.load(Ordering::SeqCst) {
        tokio::task::yield_now().await;
    }
    let dir = tempfile::tempdir().unwrap();
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(zuse_providers::mock::MockHarness {
        script: vec![AgentEvent::Done {
            status: DoneStatus::Completed,
            result: Some("served on current runtime".into()),
            error: None,
            session_id: None,
        }],
    }));
    let core = EngineCore::assemble_with_profile(
        EngineProfile::legacy_personal(dir.path(), "owner").with_durable_command_commits(),
        Arc::new(registry),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    core.rpc_service().handle(zuse_protocol::methods::MUTATE,json!({"op":"createChat","chatId":"session","deviceId":core.device_id,"cwd":dir.path(),"config":{"harness":"mock","model":"fixture","sandbox":"workspace-write"}})).await.unwrap();
    let entry:SessionCommandEntry=serde_json::from_value(json!({"id":"wake-first","issuedBy":"cloud-mailbox:hmac-sha256:fixture","issuedAt":zuse_cloud_runtime::now_ms(),"expiresAt":9_007_199_254_740_991i64,"status":"pending","payload":{"kind":"run","messageId":"first-message","request":{"prompt":"hello","harness":"mock","model":"fixture","cwd":dir.path(),"sandbox":"workspace-write","autoApprove":false,"attachments":[]}}})).unwrap();
    let runtime = &core.chat_runtime;
    let completed = Arc::new(AtomicBool::new(false));
    let observed = completed.clone();
    runtime
        .set_execution_observer(Arc::new(move |fact| {
            if fact.state == zuse_engine::execution_progress::State::Completed {
                observed.store(true, Ordering::SeqCst);
            }
            Ok(())
        }))
        .unwrap();
    tokio::time::timeout(Duration::from_millis(1500), async {
        runtime.admit("session", entry, None).await.unwrap();
        runtime.drain("session").await.unwrap();
        loop {
            let doc = runtime.reopen("session").unwrap();
            if completed.load(Ordering::SeqCst)
                && doc
                    .doc()
                    .read_commands()
                    .unwrap()
                    .iter()
                    .any(|c| c.id == "wake-first" && c.status == SessionCommandStatus::Applied)
                && !runtime.turn_in_flight("session")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("first turn completes before the status request's two second timeout");
    assert!(!check.is_finished(), "updates never gate the first turn");
    check.abort();
    server.abort();
    core.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unknown_clis_model_rejection_is_reported_as_a_typed_execution_failure() {
    use zuse_engine::execution_progress::{FailureClass, State};
    let dir = tempfile::tempdir().unwrap();
    let registry = HarnessRegistry::new();
    registry.register(Arc::new(zuse_providers::mock::MockHarness {
        script: vec![AgentEvent::Done {
            status: DoneStatus::Errored,
            result: None,
            error: Some(
                "The 'gpt-6.3-astra' model is not supported when using Codex with this account."
                    .into(),
            ),
            session_id: None,
        }],
    }));
    let core = EngineCore::assemble_with_profile(
        EngineProfile::legacy_personal(dir.path(), "owner").with_durable_command_commits(),
        Arc::new(registry),
        HarnessId::Mock,
        None,
    )
    .unwrap();
    core.rpc_service().handle(zuse_protocol::methods::MUTATE,json!({"op":"createChat","chatId":"session","deviceId":core.device_id,"cwd":dir.path(),"config":{"harness":"mock","model":"gpt-6.3-astra","sandbox":"workspace-write"}})).await.unwrap();
    let (send, mut receive) = tokio::sync::mpsc::unbounded_channel();
    core.chat_runtime
        .set_execution_observer(Arc::new(move |fact| {
            send.send(fact.clone()).unwrap();
            Ok(())
        }))
        .unwrap();
    let command:SessionCommandEntry=serde_json::from_value(json!({"id":"unknown-cli","issuedBy":"cloud-mailbox:hmac-sha256:fixture","issuedAt":zuse_cloud_runtime::now_ms(),"expiresAt":9_007_199_254_740_991i64,"status":"pending","payload":{"kind":"run","messageId":"unknown-message","request":{"prompt":"hello","harness":"mock","model":"gpt-6.3-astra","cwd":dir.path(),"sandbox":"workspace-write","autoApprove":false,"attachments":[]}}})).unwrap();
    core.chat_runtime
        .admit("session", command, None)
        .await
        .unwrap();
    core.chat_runtime.drain("session").await.unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let fact = receive.recv().await.unwrap();
            if let State::Failed(class) = fact.state {
                assert_eq!(class, FailureClass::CliModelUnsupported);
                assert!(
                    class
                        .wording()
                        .unwrap()
                        .next
                        .contains("choose another model")
                );
                break;
            }
        }
    })
    .await
    .unwrap();
    core.shutdown().await;
}
