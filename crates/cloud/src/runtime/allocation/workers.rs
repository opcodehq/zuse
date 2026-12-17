//! One queue reader dispatches bounded independent allocations through durable claims.
//!
//! The dispatcher keeps its own schedule: it wakes on the jobs `NOTIFY` a new
//! computer's job sends, at the next allocation job's own due time, and when a
//! lane finishes. It never waits for the worker's main round (lifecycle,
//! deletion, reports, sweeps) to finish first, so a new computer's start is
//! not queued behind unrelated maintenance.
use super::*;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

/// Never poll a job that is due but not claimable (held by another lease)
/// faster than this.
const UNCLAIMABLE_FLOOR: Duration = Duration::from_millis(100);

/// The earliest moment an allocation job may be claimed, with the claim's own
/// ownership and attempt predicates. A running job is due at its lease expiry.
const NEXT_DUE_SQL: &str = "SELECT min(GREATEST(j.due_at, COALESCE(j.lease_expires_at, j.due_at)))::bigint FROM zuse_rust_jobs j JOIN zuse_rust_control_owners o ON o.resource_id=j.resource_id AND o.resource_kind='workspace' AND o.backend='rust' AND o.generation=j.resource_generation WHERE j.kind=$1 AND j.state IN ('pending','running') AND j.attempts < j.max_attempts";

/// How long the dispatcher sleeps before looking at the queue again.
/// `next_due` is the earliest claimable due time (epoch ms), if any.
pub(crate) fn next_wake(now: i64, next_due: Option<i64>, idle: Duration) -> Duration {
    match next_due {
        None => idle,
        Some(due) if due <= now => UNCLAIMABLE_FLOOR.min(idle),
        // A little after the due instant, so the claim sees it as due.
        Some(due) => Duration::from_millis((due - now) as u64 + 5).min(idle),
    }
}

/// No speculative allocations: only committed, due workspace jobs can enter a lane.
/// Provider effects finish before shutdown; uncertain outcomes retain their receipts.
pub async fn run(
    runtime: Arc<RuntimeControl>,
    registry: Arc<crate::providers::registry::Registry>,
    concurrency: usize,
    kick: Arc<tokio::sync::Notify>,
    mut notifications: Option<broadcast::Receiver<crate::db::wake::Work>>,
    idle: std::time::Duration,
    cancel: CancellationToken,
) -> anyhow::Result<()> {
    use crate::db::wake::Work;
    anyhow::ensure!(
        (1..=16).contains(&concurrency),
        "invalid_allocation_concurrency"
    );
    let mut lanes = tokio::task::JoinSet::new();
    let mut signal = super::super::lifecycle::wakeup::Listener::allocation_from_env()
        .unwrap_or_else(|_| super::super::lifecycle::wakeup::Listener::disabled());
    loop {
        if cancel.is_cancelled() {
            break;
        }
        while lanes.len() < concurrency && !cancel.is_cancelled() {
            let now = clock_ms();
            let job = match jobs::claim(&runtime.pool, JOB_KIND, "workspace", now, 120_000).await {
                Ok(Some(job)) => job,
                Ok(None) => break,
                Err(_) => {
                    tracing::warn!("Allocation queue read deferred");
                    break;
                }
            };
            let (runtime, registry) = (runtime.clone(), registry.clone());
            lanes.spawn(async move {
                let provider = runtime.provider_for_job(&registry, &job).await?;
                runtime.allocation_claimed(&provider, &job, now).await
            });
        }
        // With a free lane, sleep only until the next job is due; with every
        // lane busy, a finishing lane wakes the loop.
        let wait = if lanes.len() < concurrency {
            match sqlx::query_scalar::<_, Option<i64>>(NEXT_DUE_SQL)
                .bind(JOB_KIND)
                .fetch_one(&runtime.pool)
                .await
            {
                Ok(next) => next_wake(clock_ms(), next, idle),
                Err(_) => idle,
            }
        } else {
            idle
        };
        let notified = async {
            loop {
                let Some(receiver) = notifications.as_mut() else {
                    return std::future::pending::<()>().await;
                };
                let received = receiver.recv().await;
                match received {
                    Ok(Work::Jobs | Work::All) => return,
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Lagged(_)) => return,
                    // Listening is off or shut down: due times still apply.
                    Err(broadcast::error::RecvError::Closed) => notifications = None,
                }
            }
        };
        tokio::select! {
            _ = cancel.cancelled() => break,
            result = signal.receive() => {
                if result.is_err() { signal = super::super::lifecycle::wakeup::Listener::disabled(); }
                let _ = signal.drain_ready();
            },
            result = lanes.join_next(), if !lanes.is_empty() => {
                match result {
                    Some(Ok(Ok(()))) => crate::events::hint::send(),
                    Some(Ok(Err(error))) => tracing::warn!(code=error.code, "Allocation stage deferred"),
                    Some(Err(_)) => {
                        // Join the other effects before reporting dispatcher failure.
                        while lanes.join_next().await.is_some() {}
                        anyhow::bail!("allocation_lane_failed");
                    },
                    None => {},
                }
            },
            // A new or rescheduled job (database NOTIFY), straight to this
            // dispatcher.
            () = notified => {},
            // The worker loop still kicks when it sees due allocation work;
            // it is a safety net now, not the path a new start waits on.
            _ = kick.notified() => {},
            _ = tokio::time::sleep(wait) => {},
        }
    }
    let mut failed = false;
    while let Some(result) = lanes.join_next().await {
        match result {
            Err(_) => failed = true,
            Ok(Err(error)) => {
                tracing::warn!(code = error.code, "Allocation shutdown stage deferred")
            }
            Ok(Ok(())) => {}
        }
    }
    anyhow::ensure!(!failed, "allocation_shutdown_requires_reconciliation");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wakes_at_the_next_due_job_not_the_idle_timer() {
        let idle = Duration::from_secs(300);
        assert_eq!(next_wake(1_000, None, idle), idle);
        // A readiness poll 250 ms out is looked at 250 ms out.
        assert_eq!(
            next_wake(1_000, Some(1_250), idle),
            Duration::from_millis(255)
        );
        // Due but unclaimable (another lease holds it): a short floor, no spin.
        assert_eq!(next_wake(1_000, Some(900), idle), UNCLAIMABLE_FLOOR);
        assert_eq!(next_wake(0, Some(10_000_000), idle), idle);
    }

    /// Budget: a machine that is running within a second of its create
    /// returning is seen within a quarter second of that (the old fixed 2 s
    /// poll saw it up to two seconds late), and polling settles at 2 s.
    #[test]
    fn a_new_machine_is_looked_at_soon_after_create() {
        let seen = |ready: i64| {
            let mut at = 0;
            let mut poll = 0;
            while at < ready {
                at += readiness_poll_delay_ms(poll);
                poll += 1;
            }
            at
        };
        for ready in (0..=1_000).step_by(50) {
            assert!(
                seen(ready) - ready <= 250,
                "ready at {ready} ms, seen at {}",
                seen(ready)
            );
        }
        assert!(seen(2_000) - 2_000 <= 500);
        assert_eq!(readiness_poll_delay_ms(0), 250);
        assert_eq!(readiness_poll_delay_ms(7), 2_000);
        assert_eq!(readiness_poll_delay_ms(1_000), 2_000);
    }
}
