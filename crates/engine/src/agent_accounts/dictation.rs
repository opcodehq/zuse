//! The account dictation uploads with. Dictation transcribes phrase by
//! phrase, so every phrase needs the account; refreshing it launches Codex,
//! which is far too slow to repeat per phrase.
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::time::{Duration, Instant};

/// Access token and ChatGPT account id.
pub(crate) type DictationAuth = (String, Option<String>);

/// Access tokens outlive this by far; the reuse only spares Codex launches.
const REUSE: Duration = Duration::from_secs(5 * 60);

#[derive(Default)]
pub(super) struct DictationAccount {
    /// Held across a refresh, so concurrent requests share one.
    cached: tokio::sync::Mutex<Option<Cached>>,
    /// Bumped when the signed-in account changes; older entries are stale.
    generation: AtomicU64,
}

struct Cached {
    auth: DictationAuth,
    at: Instant,
    generation: u64,
}

impl DictationAccount {
    /// The cached account while it is fresh, else the result of `refresh`.
    /// `rejected` is a token the service refused: it is never returned
    /// again, but a different token another request already fetched is.
    pub(super) async fn get<E, F>(
        &self,
        rejected: Option<&str>,
        refresh: impl FnOnce() -> F,
    ) -> Result<DictationAuth, E>
    where
        F: Future<Output = Result<DictationAuth, E>>,
    {
        let mut cached = self.cached.lock().await;
        let generation = self.generation.load(Ordering::Acquire);
        if let Some(entry) = cached.as_ref()
            && entry.generation == generation
            && entry.at.elapsed() < REUSE
            && rejected != Some(entry.auth.0.as_str())
        {
            return Ok(entry.auth.clone());
        }
        // A failed refresh is not cached: the next request tries again.
        *cached = None;
        let auth = refresh().await?;
        *cached = Some(Cached {
            auth: auth.clone(),
            at: Instant::now(),
            generation,
        });
        Ok(auth)
    }

    /// Sign-in, sign-out and account switches make the cached account stale.
    pub(super) fn forget(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
    }
}
