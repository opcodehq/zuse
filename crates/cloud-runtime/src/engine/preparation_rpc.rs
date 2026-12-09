//! A preparing computer serves diagnostics while agent execution stays gated.
use serde_json::Value;
use std::{path::PathBuf, sync::Arc};
use zuse_engine::ChatRuntime;
use zuse_rpc::{RpcError, RpcReply, RpcService, methods};

pub struct PreparationRpc {
    inner: Arc<dyn RpcService>,
    chats: ChatRuntime,
    diagnostic_cwd: PathBuf,
}
impl PreparationRpc {
    pub fn new(
        inner: Arc<dyn RpcService>,
        chats: ChatRuntime,
        diagnostic_cwd: PathBuf,
    ) -> Arc<dyn RpcService> {
        Arc::new(Self {
            inner,
            chats,
            diagnostic_cwd,
        })
    }
}
#[async_trait::async_trait]
impl RpcService for PreparationRpc {
    async fn handle(
        &self,
        method: &str,
        mut params: Value,
    ) -> std::result::Result<RpcReply, RpcError> {
        if !self.chats.preparation_ready() {
            // Stop must reach a turn even while credentials are still being
            // prepared; the engine itself gates every start, dispatch and steer.
            let interrupt = method == methods::RELAY_COMMAND
                && params["entry"]["payload"]["kind"] == "interrupt";
            if !interrupt && super::rpc_guard::blocked(method, &params) {
                return Err(RpcError::Failed("runtime_preparation_pending".into()));
            }
            if method == methods::OPEN_TERMINAL {
                let object = params
                    .as_object_mut()
                    .ok_or_else(|| RpcError::Failed("invalid_terminal_request".into()))?;
                // Checkout preparation atomically replaces its directory. A
                // diagnostic PTY must not retain the replaced empty inode.
                object.insert(
                    "cwd".into(),
                    serde_json::to_value(&self.diagnostic_cwd).map_err(|_| {
                        RpcError::Failed("runtime_diagnostic_directory_invalid".into())
                    })?,
                );
            }
        }
        self.inner.handle(method, params).await
    }
}
