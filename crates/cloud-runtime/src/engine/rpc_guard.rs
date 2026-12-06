//! Opaque gateway/local IPC cannot execute around the task's PG command lane.
use serde_json::Value;
use std::sync::Arc;
use zuse_rpc::{RpcError, RpcReply, RpcService, methods};
pub struct CanonicalTaskRpc {
    inner: Arc<dyn RpcService>,
}
impl CanonicalTaskRpc {
    pub fn new(inner: Arc<dyn RpcService>) -> Arc<dyn RpcService> {
        Arc::new(Self { inner })
    }
}
/// Execution names older clients and harness bridges have used. None is a
/// method today; they stay refused should one ever be served again.
const RETIRED: &[&str] = &[
    "ResumeSession",
    "resumeSession",
    "SetGoal",
    "setGoal",
    "RetryRun",
    "RetrySession",
    "Run",
    "StartRun",
    "Prompt",
];
pub(super) fn blocked(method: &str, params: &Value) -> bool {
    methods::request(method, params).guest_blocked || RETIRED.contains(&method)
}
#[async_trait::async_trait]
impl RpcService for CanonicalTaskRpc {
    async fn handle(&self, method: &str, params: Value) -> std::result::Result<RpcReply, RpcError> {
        if blocked(method, &params) {
            return Err(RpcError::Failed(
                "cloud_server_command_admission_required".into(),
            ));
        }
        self.inner.handle(method, params).await
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Recorder(Arc<AtomicUsize>);
    #[async_trait::async_trait]
    impl RpcService for Recorder {
        async fn handle(&self, _: &str, _: Value) -> std::result::Result<RpcReply, RpcError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            RpcReply::value(&serde_json::json!({"ok":true}))
        }
    }
    #[tokio::test]
    async fn opaque_execution_is_rejected_before_delegation_but_terminal_reads_survive() {
        let count = Arc::new(AtomicUsize::new(0));
        let rpc = CanonicalTaskRpc::new(Arc::new(Recorder(count.clone())));
        for method in [
            methods::QUEUE_COMMAND,
            methods::RELAY_COMMAND,
            methods::RETRY_DELIVERY,
            methods::QUEUE_MESSAGE,
            methods::SEND_QUEUED_MESSAGE_NOW,
            "resumeSession",
            "SetGoal",
        ] {
            assert!(rpc.handle(method, serde_json::json!({})).await.is_err());
        }
        for op in [
            "createChat",
            "setChatConfig",
            "setChatCwd",
            "setChatHost",
            "setChatArchived",
            "deleteChat",
            "forceDeleteChat",
            "unknownFutureAction",
        ] {
            assert!(
                rpc.handle(methods::MUTATE, serde_json::json!({"op":op}))
                    .await
                    .is_err()
            );
        }
        assert_eq!(count.load(Ordering::SeqCst), 0);
        rpc.handle(methods::WATCH_SESSIONS, serde_json::json!({}))
            .await
            .unwrap();
        rpc.handle(methods::SUBSCRIBE_TERMINAL, serde_json::json!({}))
            .await
            .unwrap();
        rpc.handle(methods::MUTATE, serde_json::json!({"op":"markChatSeen"}))
            .await
            .unwrap();
        assert_eq!(count.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn a_cloud_computer_exports_handoffs_but_never_receives_one() {
        let count = Arc::new(AtomicUsize::new(0));
        let rpc = CanonicalTaskRpc::new(Arc::new(Recorder(count.clone())));
        for method in [
            zuse_protocol::handoff::STAGE,
            zuse_protocol::handoff::MOVE_CLOUD_CHAT,
        ] {
            assert!(rpc.handle(method, serde_json::json!({})).await.is_err());
        }
        assert_eq!(count.load(Ordering::SeqCst), 0);
        rpc.handle(zuse_protocol::handoff::EXPORT_CLOUD, serde_json::json!({}))
            .await
            .unwrap();
        assert_eq!(count.load(Ordering::SeqCst), 1);
    }
}
