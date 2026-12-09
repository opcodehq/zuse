//! Serves `ExportHandoffCheckpoint`: capture a chat and upload it for a move
//! to a connected device. The export runs in the background and reports on
//! the handoff record, so a dropped gateway connection never stops it.
//!
//! And `ImportHandoffCheckpoint`, the way in: claim a device's checkpoint
//! (the owner created that handoff for one of this computer's
//! conversations on the API), receive it into that conversation and
//! complete it, in the background too.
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
/// How long a chat arriving on a new computer waits for the project's
/// checkout (clone, branch, setup) to be prepared.
const CHECKOUT_WAIT: Duration = Duration::from_secs(10 * 60);

/// This computer's checkout of the project. A new computer adopts its
/// conversation before the repository is in place, so a chat arriving
/// while it is still `Preparing` waits for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Checkout {
    Preparing,
    Ready,
    /// Preparation failed, and why.
    Failed(String),
}

pub struct HandoffRpc {
    inner: Arc<dyn RpcService>,
    engine: Arc<EngineRpc>,
    authority: Authority,
    bootstrap: tokio::sync::watch::Receiver<CloudRuntimeBootstrap>,
    checkout: tokio::sync::watch::Receiver<Checkout>,
    running: Arc<Mutex<HashSet<String>>>,
}

impl HandoffRpc {
    pub fn new(
        inner: Arc<dyn RpcService>,
        engine: Arc<EngineRpc>,
        authority: Authority,
        bootstrap: tokio::sync::watch::Receiver<CloudRuntimeBootstrap>,
        checkout: tokio::sync::watch::Receiver<Checkout>,
    ) -> Arc<dyn RpcService> {
        Arc::new(Self {
            inner,
            engine,
            authority,
            bootstrap,
            checkout,
            running: Arc::default(),
        })
    }
}

/// Wait until the checkout is prepared, at most `wait`.
async fn checkout_ready(
    checkout: &mut tokio::sync::watch::Receiver<Checkout>,
    wait: Duration,
) -> anyhow::Result<()> {
    let state = match tokio::time::timeout(
        wait,
        checkout.wait_for(|state| *state != Checkout::Preparing),
    )
    .await
    {
        Err(_) => anyhow::bail!(
            "The cloud computer is still preparing the project's checkout. Try the move again in a few minutes."
        ),
        Ok(Err(_)) => anyhow::bail!(
            "The cloud computer stopped preparing the project's checkout. Try the move again."
        ),
        Ok(Ok(state)) => state.clone(),
    };
    match state {
        Checkout::Failed(reason) => anyhow::bail!(
            "The cloud computer couldn't prepare the project's checkout ({reason}). Check the project's setup in Cloud settings, then try the move again."
        ),
        _ => Ok(()),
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

/// The handoff record calls a move to this computer makes. A trait so
/// tests can stand in for the API.
#[async_trait::async_trait]
pub(crate) trait Records: Send + Sync {
    async fn claim(&self, handoff: &str) -> anyhow::Result<zuse_protocol::cloud_handoff::Claimed>;
    async fn complete(&self, handoff: &str, session: &str) -> anyhow::Result<()>;
}

struct Api {
    authority: Authority,
    bootstrap: tokio::sync::watch::Receiver<CloudRuntimeBootstrap>,
}

#[async_trait::async_trait]
impl Records for Api {
    async fn claim(&self, handoff: &str) -> anyhow::Result<zuse_protocol::cloud_handoff::Claimed> {
        let boot = self.bootstrap.borrow().clone();
        crate::handoff::claim(&self.authority, &boot, handoff).await
    }
    async fn complete(&self, handoff: &str, session: &str) -> anyhow::Result<()> {
        let boot = self.bootstrap.borrow().clone();
        crate::handoff::complete(&self.authority, &boot, handoff, session).await
    }
}

/// Take a device's chat into conversation `request.chat_id`: only the
/// handoff the API holds for exactly this conversation is received.
pub(crate) async fn import(
    engine: &EngineRpc,
    records: &dyn Records,
    checkout: &mut tokio::sync::watch::Receiver<Checkout>,
    request: &wire::CloudImportRequest,
) -> anyhow::Result<zuse_engine::rpc::to_cloud::Received> {
    import_within(engine, records, checkout, request, CHECKOUT_WAIT).await
}

async fn import_within(
    engine: &EngineRpc,
    records: &dyn Records,
    checkout: &mut tokio::sync::watch::Receiver<Checkout>,
    request: &wire::CloudImportRequest,
    wait: Duration,
) -> anyhow::Result<zuse_engine::rpc::to_cloud::Received> {
    let claimed = records.claim(&request.handoff_id).await?;
    anyhow::ensure!(
        claimed.handoff.direction == zuse_protocol::cloud_handoff::Direction::ToCloud
            && claimed.handoff.handoff_id == request.handoff_id
            && claimed.handoff.session_id == request.chat_id,
        "runtime_handoff_conversation_mismatch"
    );
    // A new computer serves this before its repository is cloned: the
    // restore needs the prepared checkout, and must not race the branch
    // switch preparation makes on it.
    checkout_ready(checkout, wait).await?;
    let received = engine
        .receive_moved_chat(&request.chat_id, &claimed.links)
        .await?;
    records
        .complete(&request.handoff_id, &request.chat_id)
        .await?;
    Ok(received)
}

impl HandoffRpc {
    fn start_import(&self, request: wire::CloudImportRequest) -> Result<RpcReply, RpcError> {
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
        let (engine, authority, bootstrap, mut checkout, running) = (
            self.engine.clone(),
            self.authority.clone(),
            self.bootstrap.clone(),
            self.checkout.clone(),
            self.running.clone(),
        );
        tokio::spawn(async move {
            let handoff = request.handoff_id.clone();
            let api = Api {
                authority: authority.clone(),
                bootstrap: bootstrap.clone(),
            };
            match import(&engine, &api, &mut checkout, &request).await {
                Ok(received) => tracing::info!(
                    handoff = %handoff,
                    size_bytes = received.size_bytes,
                    download_ms = received.download_ms,
                    restore_ms = received.restore_ms,
                    "Device chat received"
                ),
                Err(error) => {
                    let reason = error.to_string();
                    tracing::warn!(handoff = %handoff, reason = %reason, "Handoff import failed");
                    let boot = bootstrap.borrow().clone();
                    if let Err(error) =
                        crate::handoff::report_failure(&authority, &boot, &handoff, &reason).await
                    {
                        tracing::warn!(error = %error, "Handoff failure report deferred");
                    }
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

#[async_trait::async_trait]
impl RpcService for HandoffRpc {
    async fn handle(&self, method: &str, params: Value) -> Result<RpcReply, RpcError> {
        if method == wire::IMPORT_CLOUD {
            let request: wire::CloudImportRequest = zuse_rpc::parse_params(params)?;
            if !valid(&request.handoff_id)
                || !request.handoff_id.starts_with("handoff_")
                || !valid(&request.chat_id)
            {
                return Err(RpcError::BadParams("invalid handoff import".into()));
            }
            return self.start_import(request);
        }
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

#[cfg(test)]
mod tests;
