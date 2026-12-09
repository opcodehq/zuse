//! Engine-owned demand, freshness and invalidation for source-control reads.
use futures::{FutureExt, future::BoxFuture};
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Notify, watch};
use zuse_protocol::git_workspace::SourceControlFrame;

type Loader = Arc<dyn Fn() -> BoxFuture<'static, Result<(Value, Duration), String>> + Send + Sync>;
const CAPACITY: usize = 256;
const LINGER: Duration = Duration::from_secs(30);

struct Entry {
    tx: watch::Sender<SourceControlFrame>,
    kick: Notify,
    epoch: AtomicU64,
    running: bool,
}

#[derive(Clone, Default)]
pub(crate) struct RefreshHub {
    entries: Arc<Mutex<HashMap<String, Arc<Entry>>>>,
}

impl RefreshHub {
    pub fn watch<F, Fut>(&self, key: String, load: F) -> watch::Receiver<SourceControlFrame>
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = Result<(Value, Duration), String>> + Send + 'static,
    {
        let mut entries = self.entries.lock().unwrap();
        if entries.len() >= CAPACITY {
            entries.retain(|_, entry| entry.running || entry.tx.receiver_count() > 0);
            if entries.len() >= CAPACITY && !entries.contains_key(&key) {
                return watch::channel(SourceControlFrame {
                    error: Some(
                        "Too many active source control views. Close unused views and retry."
                            .into(),
                    ),
                    ..Default::default()
                })
                .1;
            }
        }
        let entry = entries.entry(key.clone()).or_insert_with(|| {
            Arc::new(Entry {
                tx: watch::channel(SourceControlFrame::default()).0,
                kick: Notify::new(),
                epoch: AtomicU64::new(0),
                running: false,
            })
        });
        let rx = entry.tx.subscribe();
        if !entry.running {
            // Only this registry lock changes the lifecycle; a late unsubscribe
            // cannot stop the replacement subscriber's worker.
            // Existing inactive entries can still have a worker Arc in teardown.
            let replacement = Entry {
                tx: entry.tx.clone(),
                kick: Notify::new(),
                epoch: AtomicU64::new(entry.epoch.load(Ordering::Acquire)),
                running: true,
            };
            *entry = Arc::new(replacement);
            let worker = entry.clone();
            let hub = self.clone();
            let loader: Loader = Arc::new(move || load().boxed());
            tokio::spawn(async move {
                hub.run(key, worker, loader).await;
            });
        }
        rx
    }

    pub fn invalidate(&self, prefix: &str) {
        for (key, entry) in self.entries.lock().unwrap().iter() {
            if key.starts_with(prefix) {
                entry.epoch.fetch_add(1, Ordering::AcqRel);
                entry.kick.notify_one();
            }
        }
    }

    /// Schedule another read without discarding one in flight. File events
    /// use this: during a build they arrive faster than a read finishes, and
    /// only a mutation makes a running read wrong.
    pub fn touch(&self, prefix: &str) {
        for (key, entry) in self.entries.lock().unwrap().iter() {
            if key.starts_with(prefix) {
                entry.kick.notify_one();
            }
        }
    }

    async fn run(&self, key: String, entry: Arc<Entry>, load: Loader) {
        let mut failures = 0u32;
        let mut captured_epoch = None;
        let mut kicked = false;
        loop {
            if entry.tx.receiver_count() == 0 {
                tokio::time::sleep(LINGER).await;
                let mut entries = self.entries.lock().unwrap();
                if entry.tx.receiver_count() == 0 {
                    // Keep the last successful snapshot for a quick reopen.
                    if entries
                        .get(&key)
                        .is_some_and(|current| Arc::ptr_eq(current, &entry))
                    {
                        let cached = Entry {
                            tx: entry.tx.clone(),
                            kick: Notify::new(),
                            epoch: AtomicU64::new(entry.epoch.load(Ordering::Acquire)),
                            running: false,
                        };
                        entries.insert(key, Arc::new(cached));
                    }
                    return;
                }
            }
            if std::mem::take(&mut kicked)
                || captured_epoch.is_some_and(|epoch| epoch != entry.epoch.load(Ordering::Acquire))
            {
                let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
                loop {
                    if tokio::time::Instant::now() >= deadline {
                        break;
                    }
                    let delay = Duration::from_millis(150)
                        .min(deadline.saturating_duration_since(tokio::time::Instant::now()));
                    if tokio::time::timeout(delay, entry.kick.notified())
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            }
            let epoch = entry.epoch.load(Ordering::Acquire);
            captured_epoch = Some(epoch);
            // Consume the wake that caused this read; later invalidations
            // increment the epoch and require one new capture.
            let _ = entry.kick.notified().now_or_never();
            entry.tx.send_modify(|frame| frame.refreshing = true);
            // A client disappearing never kills an already running read.
            let started = tokio::time::Instant::now();
            let deadline = if key.starts_with("remote:") {
                Duration::from_secs(300)
            } else {
                Duration::from_secs(45)
            };
            let result = tokio::time::timeout(
                deadline,
                std::panic::AssertUnwindSafe(async { load().await }).catch_unwind(),
            )
            .await
            .map_err(|_| {
                "Source control refresh timed out. The last successful status is retained."
                    .to_owned()
            })
            .and_then(|result| {
                result
                    .unwrap_or_else(|_| Err("Source control refresh stopped unexpectedly.".into()))
            });
            tracing::debug!(
                resource = key.split(':').next().unwrap_or("source-control"),
                elapsed_ms = started.elapsed().as_millis() as u64,
                subscribers = entry.tx.receiver_count(),
                success = result.is_ok(),
                "source control refresh completed"
            );
            if epoch != entry.epoch.load(Ordering::Acquire) {
                continue;
            }
            let delay = match result {
                Ok((snapshot, delay)) => {
                    failures = 0;
                    entry.tx.send_modify(|frame| {
                        frame.reset = false;
                        frame.snapshot = Some(snapshot);
                        frame.updated_at = Some(crate::now_ms());
                        frame.error = None;
                        frame.refreshing = false;
                    });
                    delay
                }
                Err(error) => {
                    let account_changed = error.starts_with("Account changed.");
                    let authentication =
                        error.contains("not authenticated") || error.contains("not installed");
                    failures = failures.saturating_add(1);
                    entry.tx.send_modify(|frame| {
                        frame.reset = account_changed;
                        if account_changed {
                            frame.snapshot = None;
                            frame.updated_at = None;
                        }
                        frame.error = Some(error);
                        frame.refreshing = false;
                    });
                    if account_changed {
                        self.entries.lock().unwrap().remove(&key);
                        return;
                    }
                    if authentication {
                        failures = 8;
                    }
                    Duration::from_secs(5u64.saturating_mul(1 << failures.min(8)))
                        .min(Duration::from_secs(900))
                }
            };
            // Stable per-resource staggering avoids synchronized refresh bursts
            // after a window opens many repositories at once.
            use std::hash::{Hash, Hasher};
            let mut hash = std::collections::hash_map::DefaultHasher::new();
            key.hash(&mut hash);
            let jitter =
                Duration::from_millis(hash.finish() % ((delay.as_millis() as u64 / 10).max(1)));
            tokio::select! {
                _ = tokio::time::sleep(delay + jitter) => {},
                _ = entry.kick.notified() => kicked = true,
                _ = entry.tx.closed() => {},
            }
        }
    }
}
