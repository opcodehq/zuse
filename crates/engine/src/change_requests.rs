//! Demand-driven checkout change-request cache and polling streams.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use futures::StreamExt;
use futures::stream::BoxStream;
use tokio::sync::Mutex as AsyncMutex;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use zuse_protocol::CheckoutChangeRequestStatus;

use crate::repos::{CheckoutIdentity, Repos};
use crate::source_control::{
    BranchHeadContext, ChangeRequestError, ChangeRequestResolver, CheckoutChangeRequestLookup,
    CheckoutSourceContext, parse_git_remote,
};

const WITH_CHANGE_REQUEST_TTL: Duration = Duration::from_secs(60);
const WITHOUT_CHANGE_REQUEST_TTL: Duration = Duration::from_secs(300);
const FAILURE_INITIAL_BACKOFF: Duration = Duration::from_secs(20);
const FAILURE_MAX_BACKOFF: Duration = Duration::from_secs(15 * 60);
const CONTEXT_POLL_INTERVAL: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ChangeRequestCacheKey {
    pub checkout_id: String,
    pub branch: String,
    pub upstream_ref: String,
    pub remote: String,
    pub credential_scope: String,
}

#[derive(Debug, Clone, Copy)]
struct Timing {
    with_change_request_ttl: Duration,
    without_change_request_ttl: Duration,
    failure_initial_backoff: Duration,
    failure_max_backoff: Duration,
    context_poll_interval: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            with_change_request_ttl: WITH_CHANGE_REQUEST_TTL,
            without_change_request_ttl: WITHOUT_CHANGE_REQUEST_TTL,
            failure_initial_backoff: FAILURE_INITIAL_BACKOFF,
            failure_max_backoff: FAILURE_MAX_BACKOFF,
            context_poll_interval: CONTEXT_POLL_INTERVAL,
        }
    }
}

struct CacheEntry {
    state: AsyncMutex<CacheState>,
    demand: AtomicUsize,
}

struct CacheState {
    last_success: Option<CheckoutChangeRequestStatus>,
    next_refresh: Instant,
    failures: u32,
    last_error: Option<ChangeRequestError>,
    epoch: u64,
    hydrated: bool,
}

type ContextEntry = Arc<AsyncMutex<Option<(Instant, u64, CheckoutSourceContext)>>>;

struct Inner {
    repos: Repos,
    device_id: String,
    lookup: Arc<dyn CheckoutChangeRequestLookup>,
    entries: Mutex<HashMap<ChangeRequestCacheKey, Arc<CacheEntry>>>,
    timing: Timing,
    shutdown: CancellationToken,
    epoch: AtomicU64,
    refreshes: tokio::sync::watch::Sender<u64>,
    store: crate::change_request_store::ChangeRequestStore,
    contexts: Mutex<HashMap<PathBuf, ContextEntry>>,
}

/// Shared host-side cache. It owns no polling task: a stream drives refreshes only
/// while it is actively polled, so dropping the last RPC subscription stops work.
#[derive(Clone)]
pub struct CheckoutChangeRequests {
    inner: Arc<Inner>,
}

impl CheckoutChangeRequests {
    pub fn start(repos: Repos, device_id: &str) -> Self {
        Self::new(repos, device_id, Arc::new(ChangeRequestResolver::new()))
    }

    pub fn new(
        repos: Repos,
        device_id: &str,
        lookup: Arc<dyn CheckoutChangeRequestLookup>,
    ) -> Self {
        Self::with_timing(repos, device_id, lookup, Timing::default())
    }

    fn with_timing(
        repos: Repos,
        device_id: &str,
        lookup: Arc<dyn CheckoutChangeRequestLookup>,
        timing: Timing,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                store: crate::change_request_store::ChangeRequestStore::new(repos.data_dir()),
                contexts: Mutex::new(HashMap::new()),
                epoch: AtomicU64::new(0),
                refreshes: tokio::sync::watch::channel(0).0,
                repos,
                device_id: device_id.to_owned(),
                lookup,
                entries: Mutex::new(HashMap::new()),
                timing,
                shutdown: CancellationToken::new(),
            }),
        }
    }

    async fn inspect(&self, cwd: &Path) -> Result<CheckoutSourceContext, ChangeRequestError> {
        if !self.inner.lookup.share_checkout_inspection() {
            return self.inner.lookup.inspect_checkout(cwd).await;
        }
        let entry = {
            let mut contexts = self.inner.contexts.lock().unwrap();
            if contexts.len() >= 256 {
                contexts.retain(|_, entry| Arc::strong_count(entry) > 1);
            }
            contexts.entry(cwd.to_owned()).or_default().clone()
        };
        let mut cached = entry.lock().await;
        let epoch = self.inner.epoch.load(Ordering::Acquire);
        if let Some((at, observed, source)) = &*cached {
            if *observed == epoch && at.elapsed() < Duration::from_secs(1) {
                return Ok(source.clone());
            }
        }
        let source = self.inner.lookup.inspect_checkout(cwd).await?;
        *cached = Some((Instant::now(), epoch, source.clone()));
        Ok(source)
    }

    pub(crate) fn invalidate(&self) {
        let epoch = self.inner.epoch.fetch_add(1, Ordering::AcqRel) + 1;
        self.inner.refreshes.send_replace(epoch);
    }

    pub async fn watch(
        &self,
        cwd: &Path,
    ) -> Result<BoxStream<'static, CheckoutChangeRequestStatus>, ChangeRequestError> {
        self.watch_for_branch(cwd, None).await
    }

    /// Resolve a PR for the conversation-owned branch while using `cwd` only
    /// for repository/remote identity. This keeps a later checkout switch from
    /// changing which PR an older conversation displays.
    pub async fn watch_for_branch(
        &self,
        cwd: &Path,
        branch: Option<&str>,
    ) -> Result<BoxStream<'static, CheckoutChangeRequestStatus>, ChangeRequestError> {
        let identity = self
            .inner
            .repos
            .checkout_identity(cwd)
            .await
            .map_err(|_| ChangeRequestError::RepositoryUnavailable)?;
        Ok(self.watch_checkout_for_branch(cwd.to_owned(), identity, branch.map(str::to_owned)))
    }

    fn watch_checkout_for_branch(
        &self,
        cwd: PathBuf,
        identity: CheckoutIdentity,
        requested_branch: Option<String>,
    ) -> BoxStream<'static, CheckoutChangeRequestStatus> {
        let state = SubscriptionState {
            service: self.clone(),
            cwd,
            identity,
            requested_branch,
            lease: None,
            last_emitted: None,
            refreshes: self.inner.refreshes.subscribe(),
        };
        futures::stream::unfold(state, |mut state| async move {
            loop {
                if state.service.inner.shutdown.is_cancelled() {
                    return None;
                }
                let mut source = match state.service.inspect(&state.cwd).await {
                    Ok(source) => source,
                    Err(error) => {
                        tracing::debug!(%error, "change request checkout inspection unavailable");
                        if !state
                            .sleep(state.service.inner.timing.context_poll_interval)
                            .await
                        {
                            return None;
                        }
                        continue;
                    }
                };
                if let Some(branch) = state.requested_branch.as_deref()
                    && source.branch.local_branch != branch
                {
                    source.branch = BranchHeadContext::resolve(
                        branch,
                        None,
                        source.branch.remote_name.as_deref(),
                        source.branch.remote_url.as_deref(),
                    );
                }
                let mut key = cache_key(&state.identity.id, &source);
                key.credential_scope = state.service.inner.lookup.credential_scope().await;
                if state.lease.as_ref().map(|lease| &lease.key) != Some(&key) {
                    state.lease = Some(state.service.acquire(key.clone()));
                }
                let (snapshot, next_refresh) = state.service.refresh(&key, &source).await;
                if let Some(snapshot) = snapshot {
                    let semantic = SemanticStatus::from(&snapshot);
                    if state.last_emitted.as_ref() != Some(&semantic) {
                        state.last_emitted = Some(semantic);
                        return Some((snapshot, state));
                    }
                }

                let until_refresh = next_refresh.saturating_duration_since(Instant::now());
                let delay = until_refresh.min(state.service.inner.timing.context_poll_interval);
                if !state.sleep(delay).await {
                    return None;
                }
            }
        })
        .boxed()
    }

    fn acquire(&self, key: ChangeRequestCacheKey) -> DemandLease {
        let entry = {
            let mut entries = self
                .inner
                .entries
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let entry = entries
                .entry(key.clone())
                .or_insert_with(|| {
                    Arc::new(CacheEntry {
                        state: AsyncMutex::new(CacheState {
                            last_success: None,
                            next_refresh: Instant::now(),
                            failures: 0,
                            last_error: None,
                            epoch: 0,
                            hydrated: false,
                        }),
                        demand: AtomicUsize::new(0),
                    })
                })
                .clone();
            // Keep the demand transition under the entries lock. The final
            // lease drop uses that same lock before evicting, so a new watcher
            // cannot resurrect an entry after it was removed from the map.
            entry.demand.fetch_add(1, Ordering::AcqRel);
            entry
        };
        DemandLease {
            key,
            entry,
            inner: Arc::downgrade(&self.inner),
        }
    }

    async fn refresh(
        &self,
        key: &ChangeRequestCacheKey,
        source: &CheckoutSourceContext,
    ) -> (Option<CheckoutChangeRequestStatus>, Instant) {
        let entry = {
            let entries = self
                .inner
                .entries
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            entries.get(key).cloned().expect("cache entry acquired")
        };
        let mut state = entry.state.lock().await;
        let now = Instant::now();
        let epoch = self.inner.epoch.load(Ordering::Acquire);

        let persistent_key = serde_json::to_string(&(
            &key.checkout_id,
            &key.branch,
            &key.upstream_ref,
            &key.remote,
        ))
        .unwrap();
        if !state.hydrated {
            state.hydrated = true;
            if let Some(account) = &self.inner.lookup.persistence_scope().await {
                if let Some(snapshot) = self
                    .inner
                    .store
                    .branch_link(account.clone(), persistent_key.clone())
                    .await
                {
                    state.last_success = Some(snapshot.clone());
                    return (Some(snapshot), now);
                }
            }
        }
        if now < state.next_refresh && state.epoch == epoch {
            return (state.last_success.clone(), state.next_refresh);
        }

        let result = self.inner.lookup.resolve_github_source(source).await;
        if epoch != self.inner.epoch.load(Ordering::Acquire)
            || key.credential_scope != self.inner.lookup.credential_scope().await
        {
            state.next_refresh = Instant::now();
            return (state.last_success.clone(), state.next_refresh);
        }
        state.epoch = epoch;
        match result {
            Ok(change_request) => {
                let ttl = if change_request.is_some() {
                    self.inner.timing.with_change_request_ttl
                } else {
                    self.inner.timing.without_change_request_ttl
                };
                let snapshot = CheckoutChangeRequestStatus {
                    error: None,
                    checkout_id: key.checkout_id.clone(),
                    device_id: self.inner.device_id.clone(),
                    cwd: source.checkout_root.to_string_lossy().into_owned(),
                    branch: source.branch.local_branch.clone(),
                    change_request,
                    updated_at: chrono::Utc::now(),
                };
                if let Some(account) = self.inner.lookup.persistence_scope().await {
                    self.inner
                        .store
                        .save_branch_link(account, persistent_key, &snapshot)
                        .await;
                }
                state.last_success = Some(snapshot.clone());
                state.next_refresh = Instant::now() + ttl;
                state.failures = 0;
                state.last_error = None;
                (Some(snapshot), state.next_refresh)
            }
            Err(error) => {
                state.failures = state.failures.saturating_add(1);
                let delay = failure_backoff(
                    self.inner.timing.failure_initial_backoff,
                    self.inner.timing.failure_max_backoff,
                    state.failures,
                );
                let delay = if matches!(
                    error,
                    ChangeRequestError::Authentication
                        | ChangeRequestError::CliUnavailable
                        | ChangeRequestError::CliOutdated
                        | ChangeRequestError::RateLimited
                ) {
                    self.inner.timing.failure_max_backoff
                } else {
                    delay
                };
                state.next_refresh = Instant::now() + delay;
                if state.last_error != Some(error) {
                    tracing::warn!(%error, "change request refresh failed; retaining last success");
                    state.last_error = Some(error);
                }
                let mut failed =
                    state
                        .last_success
                        .clone()
                        .unwrap_or_else(|| CheckoutChangeRequestStatus {
                            error: None,
                            checkout_id: key.checkout_id.clone(),
                            device_id: self.inner.device_id.clone(),
                            cwd: source.checkout_root.to_string_lossy().into_owned(),
                            branch: source.branch.local_branch.clone(),
                            change_request: None,
                            updated_at: chrono::DateTime::UNIX_EPOCH,
                        });
                failed.error = Some(error.to_string());
                state.last_success = Some(failed.clone());
                (Some(failed), state.next_refresh)
            }
        }
    }

    pub fn shutdown(&self) {
        self.inner.shutdown.cancel();
    }
}

struct DemandLease {
    key: ChangeRequestCacheKey,
    entry: Arc<CacheEntry>,
    inner: Weak<Inner>,
}

impl Drop for DemandLease {
    fn drop(&mut self) {
        if self.entry.demand.fetch_sub(1, Ordering::AcqRel) != 1 {
            return;
        }
        let Some(inner) = self.inner.upgrade() else {
            return;
        };
        let mut entries = inner.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let is_cached_entry = entries
            .get(&self.key)
            .is_some_and(|entry| Arc::ptr_eq(entry, &self.entry));
        if is_cached_entry && self.entry.demand.load(Ordering::Acquire) == 0 {
            entries.remove(&self.key);
        }
    }
}

struct SubscriptionState {
    service: CheckoutChangeRequests,
    cwd: PathBuf,
    identity: CheckoutIdentity,
    requested_branch: Option<String>,
    lease: Option<DemandLease>,
    last_emitted: Option<SemanticStatus>,
    refreshes: tokio::sync::watch::Receiver<u64>,
}

impl SubscriptionState {
    async fn sleep(&mut self, duration: Duration) -> bool {
        tokio::select! {
            _ = self.service.inner.shutdown.cancelled() => false,
            _ = tokio::time::sleep(duration) => true,
            _ = self.refreshes.changed() => true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SemanticStatus {
    error: Option<String>,
    checkout_id: String,
    device_id: String,
    cwd: String,
    branch: String,
    change_request: Option<zuse_protocol::ChangeRequestSummary>,
}

impl From<&CheckoutChangeRequestStatus> for SemanticStatus {
    fn from(status: &CheckoutChangeRequestStatus) -> Self {
        Self {
            error: status.error.clone(),
            checkout_id: status.checkout_id.clone(),
            device_id: status.device_id.clone(),
            cwd: status.cwd.clone(),
            branch: status.branch.clone(),
            change_request: status.change_request.clone(),
        }
    }
}

fn cache_key(checkout_id: &str, source: &CheckoutSourceContext) -> ChangeRequestCacheKey {
    let remote = source
        .branch
        .remote_url
        .as_deref()
        .and_then(parse_git_remote)
        .map(|remote| {
            format!(
                "{}/{}/{}",
                remote.host.to_ascii_lowercase(),
                remote.owner.to_ascii_lowercase(),
                remote.repository.to_ascii_lowercase()
            )
        })
        .unwrap_or_default();
    ChangeRequestCacheKey {
        checkout_id: checkout_id.to_owned(),
        branch: source.branch.local_branch.clone(),
        upstream_ref: source.branch.upstream_ref.clone().unwrap_or_default(),
        remote,
        credential_scope: String::new(),
    }
}

fn failure_backoff(initial: Duration, maximum: Duration, failures: u32) -> Duration {
    let exponent = failures.saturating_sub(1).min(31);
    initial.saturating_mul(1_u32 << exponent).min(maximum)
}
