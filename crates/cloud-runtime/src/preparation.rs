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

/// How a fresh computer's selected agent reaches its model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentAccess {
    /// A connected agent account, delivered by the server's broker.
    Account,
    /// Zuse credits, through the managed inference relay.
    Credits,
    /// Nothing the server brokers (test fixtures, legacy images).
    Unbrokered,
}

/// Whether this start runs its agent and first turn alongside the GitHub
/// checkout instead of after it. It is the one start every entry point takes
/// (desktop, web, Zapper, Zapper thread, Slack): only what the server sealed
/// into the launch decides it, never which model, payer or caller asked.
pub fn starts_alongside_checkout(
    canonical_task: bool,
    initial_task: bool,
    server_admitted_fast_start: bool,
    access: AgentAccess,
    interrupted_preparation: bool,
) -> bool {
    canonical_task
        && initial_task
        && server_admitted_fast_start
        && access != AgentAccess::Unbrokered
        && !interrupted_preparation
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

    #[test]
    fn credits_and_accounts_both_start_alongside_checkout() {
        for access in [AgentAccess::Account, AgentAccess::Credits] {
            assert!(starts_alongside_checkout(true, true, true, access, false));
            // Retained starts, older delivery, unflagged launches and an
            // interrupted preparation keep the gated path.
            assert!(!starts_alongside_checkout(false, true, true, access, false));
            assert!(!starts_alongside_checkout(true, false, true, access, false));
            assert!(!starts_alongside_checkout(true, true, false, access, false));
            assert!(!starts_alongside_checkout(true, true, true, access, true));
        }
        assert!(!starts_alongside_checkout(
            true,
            true,
            true,
            AgentAccess::Unbrokered,
            false
        ));
    }

    /// The agent is ready while the checkout is still running: a checkout
    /// that only finishes after the agent reports ready must not deadlock or
    /// wait, and the whole start takes about the longer of the two, not
    /// their sum.
    /// The clock is virtual: the budget is exact, not a flaky wall time.
    #[tokio::test(start_paused = true)]
    async fn agent_readiness_overlaps_the_checkout() {
        use std::time::Duration;
        let checkout_running = Arc::new(tokio::sync::Notify::new());
        let running = checkout_running.clone();
        let started = tokio::time::Instant::now();
        let mut agent_ready_at = None;
        let outcome = join_repository_and_credentials(
            async move {
                running.notify_one();
                // A clone that takes 3 s.
                tokio::time::sleep(Duration::from_secs(3)).await;
                Ok("checkout")
            },
            async {
                // Agent access starts while the clone is running and takes 1 s.
                checkout_running.notified().await;
                tokio::time::sleep(Duration::from_secs(1)).await;
                agent_ready_at = Some(started.elapsed());
                Ok(())
            },
        )
        .await;
        assert_eq!(outcome.unwrap(), "checkout");
        // The agent is ready a second in, two seconds before the checkout
        // finishes, and the start takes the longer of the two, not the sum.
        let ready = agent_ready_at.unwrap();
        assert!(ready >= Duration::from_secs(1) && ready < Duration::from_millis(1100));
        let total = started.elapsed();
        assert!(total >= Duration::from_secs(3) && total < Duration::from_millis(3100));
    }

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
