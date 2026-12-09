//! Opaque gateway/local IPC cannot execute around the task's PG command lane.
use serde_json::Value;
use std::sync::Arc;
use zuse_rpc::{RpcError, RpcReply, RpcService, methods};
pub struct CanonicalTaskRpc {
    inner: Arc<dyn RpcService>,
    publications: Option<crate::publications::RuntimePublisher>,
    canonical_admission: bool,
}
impl CanonicalTaskRpc {
    pub fn new(inner: Arc<dyn RpcService>) -> Arc<dyn RpcService> {
        Arc::new(Self {
            inner,
            publications: None,
            canonical_admission: true,
        })
    }
    pub fn with_publications(
        inner: Arc<dyn RpcService>,
        publications: crate::publications::RuntimePublisher,
    ) -> Arc<dyn RpcService> {
        Arc::new(Self {
            inner,
            publications: Some(publications),
            canonical_admission: false,
        })
    }
}
pub(super) fn blocked(method: &str, params: &Value) -> bool {
    if method == methods::MUTATE {
        return !matches!(
            params["op"].as_str(),
            Some("renameChat" | "markChatSeen" | "changeSidebarPin")
        );
    }
    matches!(
        method,
        methods::QUEUE_COMMAND
            | methods::RELAY_COMMAND
            | methods::RETRY_DELIVERY
            | methods::CREATE_THREAD_SESSION
            | methods::FORK_SIDE_CHAT
            | methods::QUEUE_MESSAGE
            | methods::UPDATE_QUEUED_MESSAGE
            | methods::BEGIN_QUEUED_MESSAGE_EDIT
            | methods::RENEW_QUEUED_MESSAGE_EDIT
            | methods::FINISH_QUEUED_MESSAGE_EDIT
            | methods::MOVE_QUEUED_MESSAGE
            | methods::REMOVE_QUEUED_MESSAGE
            | methods::SEND_QUEUED_MESSAGE_NOW
            | methods::STEER_QUEUED_MESSAGE_NOW
            | methods::WATCH_QUEUE
            | methods::IMPORT_LOCAL_WORKSPACE
            | methods::STOP_ENGINE
            // Handoff on a cloud computer is export only
            // (`ExportHandoffCheckpoint`, served by `HandoffRpc`). It never
            // receives, stages or adopts a chat from elsewhere.
            | zuse_protocol::handoff::STAGE
            | zuse_protocol::handoff::MOVE_CLOUD_CHAT
            | "ResumeSession"
            | "resumeSession"
            | "SetGoal"
            | "setGoal"
            | "RetryRun"
            | "RetrySession"
            | "Run"
            | "StartRun"
            | "Prompt"
    )
}
#[async_trait::async_trait]
impl RpcService for CanonicalTaskRpc {
    async fn handle(&self, method: &str, params: Value) -> std::result::Result<RpcReply, RpcError> {
        if matches!(
            method,
            crate::publications::PUBLISH
                | crate::publications::LIST
                | crate::publications::UNPUBLISH
                | crate::publications::CONFIGURE_PREVIEW
                | crate::publications::LIST_PREVIEWS
        ) {
            let publisher = self
                .publications
                .as_ref()
                .ok_or_else(|| RpcError::Failed("Publishing requires a cloud computer".into()))?;
            let mut params = params;
            if let Some(object) = params.as_object_mut() {
                object.remove("targetDeviceId");
                object.remove("chatId");
            }
            let value = publisher
                .handle(method, params)
                .await
                .map_err(|error| RpcError::Failed(format!("{error:#}")))?;
            return RpcReply::value(&value);
        }
        if self.canonical_admission && blocked(method, &params) {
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
    async fn publication_extension_preserves_the_wrapped_admission_policy() {
        let bootstrap = serde_json::from_value(serde_json::json!({"workspaceId":"workspace","zuseAccountId":"owner","chatId":"chat","initialSessionId":"session","runtimeCredential":"first","runtimeGeneration":1,"gatewayEpoch":1,"runtimeCredentialExpiresAt":crate::now_ms()+60_000,"gatewayUrl":"wss://api.test.example","gatewayProtocol":"fixture","rpcProtocol":"zuse-rpc-v1","sealedTranscriptKey":"fixture"})).unwrap();
        let (_sender, credentials) = tokio::sync::watch::channel(bootstrap);
        let publisher = crate::publications::RuntimePublisher::new(
            crate::Authority::new("https://api.example").unwrap(),
            credentials,
            std::path::PathBuf::from("/checkout"),
        );
        let count = Arc::new(AtomicUsize::new(0));
        let plain = CanonicalTaskRpc::with_publications(
            Arc::new(Recorder(count.clone())),
            publisher.clone(),
        );
        plain.handle("Run", serde_json::json!({})).await.unwrap();
        let guarded = CanonicalTaskRpc::with_publications(
            CanonicalTaskRpc::new(Arc::new(Recorder(count.clone()))),
            publisher,
        );
        assert!(guarded.handle("Run", serde_json::json!({})).await.is_err());
        assert!(plain.handle(crate::publications::PUBLISH, serde_json::json!({"chatId":"chat","targetDeviceId":"runtime","selectedPath":"."})).await.is_err());
        assert_eq!(count.load(Ordering::SeqCst), 1);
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
