//! Overlap independent access preparation without abandoning a checkout writer.
use std::{future::Future, sync::Arc};
use zuse_protocol::cloud_auth::CloudAuthProvider;

/// Only APIs that advertise support receive the new stage. Older authorities
/// still use the same admission barrier, without rejecting an unknown report.
pub fn credential_reports_supported(ingress: &serde_json::Value) -> bool {
    ingress.get("credentialPreparationVersion") == Some(&serde_json::json!(1))
}

/// Runtime publication and access APIs require the gateway's durable storage bind.
/// This is a local watch notification, not another authority round trip.
pub async fn wait_startup_binding(
    bootstrap: &zuse_protocol::cloud::CloudRuntimeBootstrap,
    mut updates: tokio::sync::watch::Receiver<zuse_protocol::cloud::CloudRuntimeBootstrap>,
    cancel: &tokio_util::sync::CancellationToken,
) -> anyhow::Result<()> {
    if bootstrap.extra.get("startupBindingVersion") != Some(&serde_json::json!(2)) {
        return Ok(());
    }
    loop {
        {
            let current = updates.borrow();
            anyhow::ensure!(
                current.workspace_id == bootstrap.workspace_id
                    && current.runtime_generation == bootstrap.runtime_generation
                    && current.gateway_epoch == bootstrap.gateway_epoch,
                "runtime_authority_fenced"
            );
            if current.extra.get("startupBindingCommitted") == Some(&serde_json::json!(true)) {
                return Ok(());
            }
        }
        tokio::select! {
            _ = cancel.cancelled() => anyhow::bail!("runtime_preparation_cancelled"),
            result = updates.changed() => { result.map_err(|_| anyhow::anyhow!("runtime_gateway_unavailable"))?; }
        }
    }
}

/// Reuse the selected broker's in-memory grant and recipient identity when
/// installing the harness; other agents remain lazy and obtain no grants here.
pub fn reuse_selected<T>(
    selected: Option<&(CloudAuthProvider, Arc<T>)>,
    provider: CloudAuthProvider,
    create: impl FnOnce() -> anyhow::Result<Arc<T>>,
) -> anyhow::Result<Arc<T>> {
    match selected.filter(|(selected, _)| *selected == provider) {
        Some((_, broker)) => Ok(broker.clone()),
        None => create(),
    }
}

/// Access checks do not depend on a progress report reaching the server first.
/// The outer result fences a rejected report; the inner result lets callers
/// publish the access failure before returning it. Only cancellable access I/O
/// belongs here, never a blocking checkout or another filesystem writer.
pub async fn access_with_progress<T>(
    progress: impl Future<Output = anyhow::Result<()>>,
    access: impl Future<Output = anyhow::Result<T>>,
) -> anyhow::Result<anyhow::Result<T>> {
    let (_, access) = tokio::try_join!(progress, async { Ok::<_, anyhow::Error>(access.await) })?;
    Ok(access)
}

/// Do not use try_join: dropping spawn_blocking's handle does not stop Git's
/// disk writes. On either failure/cancellation, drain both futures before the
/// caller can park or release storage. A checkout failure keeps precedence.
pub async fn join_repository_and_credentials<T>(
    repository: impl Future<Output = anyhow::Result<T>>,
    credentials: impl Future<Output = anyhow::Result<()>>,
) -> anyhow::Result<T> {
    let (repository, credentials) = tokio::join!(repository, credentials);
    let repository = repository?;
    credentials?;
    Ok(repository)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::oneshot;

    #[tokio::test]
    async fn cancellation_drains_checkout_before_storage_can_be_parked() {
        let cancel = tokio_util::sync::CancellationToken::new();
        let stopped = cancel.clone();
        let (release_git, wait_git) = oneshot::channel();
        let task = tokio::spawn(join_repository_and_credentials(
            async move {
                wait_git.await.unwrap();
                Ok(())
            },
            async move {
                stopped.cancelled().await;
                anyhow::bail!("runtime_preparation_cancelled")
            },
        ));
        cancel.cancel();
        tokio::task::yield_now().await;
        assert!(!task.is_finished());
        release_git.send(()).unwrap();
        assert_eq!(
            task.await.unwrap().unwrap_err().to_string(),
            "runtime_preparation_cancelled"
        );
    }
}
