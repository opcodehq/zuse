//! Serves `ExportHandoffCheckpoint`: capture a chat and upload it for a move
//! to a connected device. The export runs in the background and reports on
//! the handoff record, so a dropped gateway connection never stops it.
use crate::authority::Authority;
use serde_json::Value;
use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use zuse_engine::EngineRpc;
use zuse_engine::rpc::handoff::HandoffTurn;
use zuse_protocol::SessionStatus;
use zuse_protocol::cloud::CloudRuntimeBootstrap;
use zuse_protocol::handoff as wire;
use zuse_rpc::{RpcError, RpcReply, RpcService};

/// How long an export waits for an interrupted turn to stop.
const SETTLE: Duration = Duration::from_secs(90);

pub struct HandoffRpc {
    inner: Arc<dyn RpcService>,
    engine: Arc<EngineRpc>,
    authority: Authority,
    bootstrap: tokio::sync::watch::Receiver<CloudRuntimeBootstrap>,
    running: Arc<Mutex<HashSet<String>>>,
}

impl HandoffRpc {
    pub fn new(
        inner: Arc<dyn RpcService>,
        engine: Arc<EngineRpc>,
        authority: Authority,
        bootstrap: tokio::sync::watch::Receiver<CloudRuntimeBootstrap>,
    ) -> Arc<dyn RpcService> {
        Arc::new(Self {
            inner,
            engine,
            authority,
            bootstrap,
            running: Arc::default(),
        })
    }
}

fn valid(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 200
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':' | b'.'))
}

async fn export(
    engine: Arc<EngineRpc>,
    authority: Authority,
    bootstrap: tokio::sync::watch::Receiver<CloudRuntimeBootstrap>,
    request: wire::CloudExportRequest,
) -> anyhow::Result<()> {
    let started = Instant::now();
    // What the handoff's interrupt did to the chat's turn moves with it: the
    // destination continues a stopped turn. Other chats on this computer go
    // on; only one working in the same folder refuses the capture.
    let mut turn = HandoffTurn::default();
    let capture = loop {
        match engine.chat_turn_status(&request.chat_id) {
            Some(SessionStatus::Working) => turn.interrupted = true,
            Some(SessionStatus::AwaitingInput) => {
                turn.interrupted = true;
                turn.approval_cancelled = true;
            }
            _ => {}
        }
        match engine.capture_chat_handoff(&request.chat_id, turn).await {
            Err(RpcError::Failed(reason))
                if reason == zuse_engine::rpc::handoff::CHAT_RUNNING
                    && started.elapsed() < SETTLE =>
            {
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            Err(RpcError::Failed(reason)) if reason == zuse_engine::rpc::handoff::CHAT_RUNNING => {
                anyhow::bail!(
                    "A turn is still running on the cloud computer. Stop it and try again."
                )
            }
            other => break other.map_err(|e| anyhow::anyhow!("{e}"))?,
        }
    };
    let manifest = &capture.checkpoint.manifest;
    let source = zuse_protocol::cloud_handoff::Source {
        head: manifest.head.clone(),
        head_tree: manifest.head_tree.clone(),
        worktree_tree: manifest.worktree_tree.clone(),
        base: manifest.base.clone(),
        branch: manifest.branch.clone(),
    };
    let uploading = Instant::now();
    let boot = bootstrap.borrow().clone();
    crate::handoff::upload(
        &authority,
        &boot,
        &request.handoff_id,
        capture.checkpoint.file.path(),
        &capture.checkpoint.sha256,
        source,
    )
    .await?;
    tracing::info!(
        handoff = %request.handoff_id,
        size_bytes = capture.checkpoint.size_bytes,
        capture_ms = capture.capture_ms,
        upload_ms = uploading.elapsed().as_millis() as u64,
        "Handoff checkpoint uploaded"
    );
    Ok(())
}

#[async_trait::async_trait]
impl RpcService for HandoffRpc {
    async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
        if method != wire::EXPORT_CLOUD {
            return self.inner.handle(method, params).await;
        }
        let request: wire::CloudExportRequest = zuse_rpc::parse_params(params)?;
        if !valid(&request.handoff_id) || !valid(&request.chat_id) {
            return Err(RpcError::BadParams("invalid handoff export".into()));
        }
        let accepted = wire::CloudExportAccepted {
            handoff_id: request.handoff_id.clone(),
        };
        if !self
            .running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(request.handoff_id.clone())
        {
            return RpcReply::value(&accepted);
        }
        let (engine, authority, bootstrap, running) = (
            self.engine.clone(),
            self.authority.clone(),
            self.bootstrap.clone(),
            self.running.clone(),
        );
        tokio::spawn(async move {
            let handoff = request.handoff_id.clone();
            if let Err(error) = export(engine, authority.clone(), bootstrap.clone(), request).await
            {
                let reason = error.to_string();
                tracing::warn!(handoff = %handoff, reason = %reason, "Handoff export failed");
                let boot = bootstrap.borrow().clone();
                if let Err(error) =
                    crate::handoff::report_failure(&authority, &boot, &handoff, &reason).await
                {
                    tracing::warn!(error = %error, "Handoff failure report deferred");
                }
            }
            running
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&handoff);
        });
        RpcReply::value(&accepted)
    }
}
