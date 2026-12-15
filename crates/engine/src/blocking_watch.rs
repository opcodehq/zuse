//! Says so when the runtime's capped blocking pool stops taking work. Everything
//! that needs a blocking thread then waits (DNS, files, chats), which otherwise
//! shows up only as unrelated timeouts.
use std::time::{Duration, Instant};
use tokio::task::JoinHandle;

/// Rare enough not to matter for battery life.
const INTERVAL: Duration = Duration::from_secs(30);
const LATE: Duration = Duration::from_secs(5);

pub(crate) async fn run() {
    let mut interval = tokio::time::interval(INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        let started = Instant::now();
        if let Some(probe) = late_probe(LATE).await {
            tracing::warn!(
                waited_s = started.elapsed().as_secs(),
                "engine blocking threads are all busy; chats, files and network requests are waiting"
            );
            let _ = probe.await;
            tracing::info!(
                waited_s = started.elapsed().as_secs(),
                "engine blocking threads are available again"
            );
        }
    }
}

/// Queues an empty job and returns it if no thread picked it up within `limit`.
async fn late_probe(limit: Duration) -> Option<JoinHandle<()>> {
    let mut probe = tokio::task::spawn_blocking(|| ());
    match tokio::time::timeout(limit, &mut probe).await {
        Ok(_) => None,
        Err(_) => Some(probe),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_blocking_pool_is_noticed_until_it_drains() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .max_blocking_threads(1)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            assert!(late_probe(Duration::from_secs(5)).await.is_none());
            let (release, held) = std::sync::mpsc::channel::<()>();
            let busy = tokio::task::spawn_blocking(move || {
                let _ = held.recv();
            });
            let late = late_probe(Duration::from_millis(50)).await;
            drop(release);
            busy.await.unwrap();
            late.expect("a full pool is reported").await.unwrap();
            assert!(late_probe(Duration::from_secs(5)).await.is_none());
        });
    }
}
