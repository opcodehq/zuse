//! CheckoutDiffSync — checkout-scoped working-tree diff production (feature-inventory
//! §3.5; port of zuse's `checkout-diff-sync.ts` + `git-metadata-sync.ts`).
//!
//! Chats do not own working-tree state: a concrete Git checkout does. This service
//! groups this device's chats by their canonical checkout identity (`chat.cwd` →
//! [`Repos::checkout_identity`]), computes one bounded atomic snapshot per checkout,
//! and publishes it three ways:
//!
//! - the local `WatchCheckoutDiffs` stream (a watch channel of every checkout's
//!   latest [`CheckoutDiff`]);
//! - a [`DiffSidecar`] JSON `POST {edge}/diff/{chatId}` for every syncing chat of
//!   the checkout (bearer = engine edge token), so "review pending changes while
//!   the host sleeps" works;
//! Checkout snapshots remain live checkout state. Conversation branch identity
//! is captured by the command host and is never rewritten from this watcher;
//! otherwise one checkout change would relabel every chat sharing that folder.
//!
//! Archived chats are ignored: they get no entry, no watcher, and no captures
//! (an entry whose every chat was archived is dropped on the next reconcile;
//! unarchiving re-adds it).
//!
//! Fast recursive watches on the process-wide [`FsWatchHub`] (one watcher thread
//! for every checkout; debounced [`WATCH_DEBOUNCE`]) are backed by a slow
//! 2-minute repair tick because native watchers may coalesce or drop events.
//! Unwatched worktrees also poll every five seconds, including watch failures.
//! Snapshots carry a sha256 checksum; an unchanged checksum publishes nothing.
//!
//! Reconcile is deliberately damped, because it runs on *every* workspace chat
//! row change — including the `checkoutId` writes reconcile itself makes.
//! Checkout identities are memoized per cwd (chat-watch reconciles spawn
//! no git; the repair tick revalidates), and an entry whose chats vanish is torn
//! down only after [`REPAIR_INTERVAL`] of continuous absence rather than on the
//! first pass that misses it. See [`resolve_identity`] for the incident this
//! guards against.
//!
//! Beyond the working-tree watch, the service also answers one-shot
//! `GetCheckoutDiff` captures for the Changes pane's scopes: *branch changes*
//! (vs `merge-base(baseRef, HEAD)`, same capture path with the base overridden)
//! and *latest turn* (vs a temp-index `write-tree` snapshot taken when a turn
//! dispatches — see [`CheckoutDiffSync::note_turn_start`]). Those snapshots
//! live in Zuse's own object store, never the checkout's — see
//! [`turn_snapshot`].

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::io::AsyncReadExt;
use tokio::sync::{Notify, mpsc, watch};
use tokio_util::sync::CancellationToken;

use zuse_protocol::{Chat, CheckoutDiff, DiffFileSummary};

use crate::EngineError;
use crate::doc_host::EdgeConfig;
use crate::fs_watch::{FsWatch, FsWatchHub};
use crate::repos::{CheckoutIdentity, Repos};
use crate::workspace_host::WorkspaceHost;

pub(crate) mod git_status;
mod restore;
mod saved_turn;
pub(crate) use saved_turn::capture_saved_turn_diff;
mod turn_snapshot;

pub use turn_snapshot::{TreeSnapshot, snapshot_tree};

/// Hard cap on the unified patch (plus untracked hunks) — "Partial snapshot".
pub const MAX_PATCH_BYTES: usize = 3 * 1024 * 1024;
pub const MAX_DIFF_SOURCE_BYTES: usize = 2 * 1024 * 1024;
/// Trailing debounce after a filesystem event burst.
const WATCH_DEBOUNCE: Duration = Duration::from_millis(500);
/// Quiet time after an edit when captures are cheap; large checkouts earn
/// more, up to [`WATCH_DEBOUNCE`], so a capture cannot run back to back.
const WATCH_DEBOUNCE_MIN: Duration = Duration::from_millis(150);
/// Slow repair pass: re-reconcile + re-sync every checkout.
const REPAIR_INTERVAL: Duration = Duration::from_secs(300);
/// Keep edits visible when native watches fail or the worktree exceeds the budget.
const UNWATCHED_POLL_INTERVAL: Duration = Duration::from_secs(5);
const UNWATCHED_POLL_MAX_INTERVAL: Duration = Duration::from_secs(30);
/// How long an archived chat stays tracked after its last viewer leaves —
/// flicking between chats must not tear down and rebuild (full capture) its
/// checkout every time.
const INTEREST_LINGER: Duration = Duration::from_secs(30);
/// Max subdirectories a checkout may have before we skip its live recursive
/// watch (one OS watch per dir; past this the watcher thread's own bookkeeping
/// costs more than instant diffs are worth). A normal source tree is well
/// under this; a node_modules/vendored tree blows past it. The repair tick
/// still covers skipped checkouts.
const MAX_WATCH_DIRS: usize = crate::fs_watch::MAX_WATCH_DIRS;
/// `git hash-object -t tree /dev/null` — diff base for repos with no commits yet.
const EMPTY_TREE_SHA: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// Latest-only diff sidecar published to each chat's session DO slot
/// (`POST /diff/{chatId}`; shape: edge/src/session-doc/sidecar.ts).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffSidecar {
    pub chat_id: String,
    pub device_id: String,
    pub checkout_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head_sha: Option<String>,
    pub patch: String,
    pub files: Vec<DiffFileSummary>,
    pub additions: u32,
    pub deletions: u32,
    pub truncated: bool,
    /// Epoch millis.
    pub published_at: i64,
}

/// One bounded atomic snapshot of a checkout's working tree.
#[derive(Debug, Clone)]
pub struct DiffSnapshot {
    pub git_status: Option<(Vec<zuse_protocol::GitFileStatus>, bool)>,
    pub branch: String,
    pub head_sha: Option<String>,
    pub patch: String,
    pub files: Vec<DiffFileSummary>,
    pub additions: u32,
    pub deletions: u32,
    pub truncated: bool,
    pub checksum: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffFileTextPair {
    pub old_text: Option<String>,
    pub new_text: Option<String>,
    pub old_content_hash: Option<String>,
    pub new_content_hash: Option<String>,
    pub binary: bool,
    pub truncated: bool,
}

struct CheckoutEntry {
    identity: CheckoutIdentity,
    chats: Mutex<Vec<Chat>>,
    /// Last published checksum — unchanged snapshots publish nothing.
    checksum: Mutex<Option<String>>,
    /// Set when a reconcile pass finds no chats for this checkout; cleared the
    /// moment chats reappear. The entry (watchers, checksum state, published
    /// diff) is only torn down after `orphan_grace` of *continuous* absence:
    /// tearing down and re-adding restarts a full capture, which costs seconds
    /// of CPU on a big checkout, so a single flapping chat-watch emission or
    /// transient identity failure must never destroy a live entry.
    orphaned_since: Mutex<Option<std::time::Instant>>,
    /// A kick arrived while orphaned and was skipped — a chat-less checkout
    /// is not worth a capture. Reconcile re-kicks if chats come back.
    skipped_while_orphaned: AtomicBool,
    /// Kick channel into the entry's debounce/sync task.
    kick_tx: mpsc::UnboundedSender<()>,
    /// Keeps the recursive fs watches alive on the shared [`FsWatchHub`];
    /// dropped on entry close. Filled asynchronously — watcher setup (budget
    /// walk + FSEvents registration) can block for seconds, so [`add_entry`]
    /// does it off the runtime and attaches the result here once ready.
    watchers: Mutex<Vec<CheckoutWatch>>,
}

struct CheckoutWatch {
    path: PathBuf,
    handle: FsWatch,
}

/// A git-dir-only watch misses raw edits; any failed watch can miss changes too.
fn needs_polling(identity: &CheckoutIdentity, watchers: &[CheckoutWatch]) -> bool {
    [&identity.root, &identity.git_dir].iter().any(|path| {
        !watchers
            .iter()
            .any(|watch| path.starts_with(&watch.path) && watch.handle.is_live())
    })
}

/// Working-tree snapshot recorded when a chat's turn dispatches — the diff
/// base for the Changes pane's "Latest turn" scope. Its latest private pack
/// survives restart and checkout reclamation.
#[derive(Debug, Clone)]
pub struct TurnSnapshot {
    /// Canonical checkout root the tree was captured in.
    pub root: PathBuf,
    /// The tracked + untracked (unignored) tree, with the object store that
    /// holds it. The latest durable base survives shutdown; a replaced base
    /// retires after its last active reader.
    pub tree: TreeSnapshot,
    pub at: chrono::DateTime<chrono::Utc>,
}

struct DiffSyncInner {
    repos: Repos,
    workspace: WorkspaceHost,
    device_id: String,
    edge: Option<EdgeConfig>,
    http: reqwest::Client,
    entries: Mutex<HashMap<String, Arc<CheckoutEntry>>>,
    /// Serializes [`reconcile`] passes. Concurrent passes (chat-watch task vs.
    /// `reconcile_now`) can both observe a checkout as missing and both
    /// `add_entry` it — the second insert silently replaces the first entry,
    /// discarding its checksum state and kicking a redundant full capture.
    reconcile_gate: tokio::sync::Mutex<()>,
    /// cwd → resolved checkout identity. See [`resolve_identity`].
    identities: Mutex<HashMap<String, CheckoutIdentity>>,
    /// How long an entry may sit chat-less before reconcile removes it.
    orphan_grace: Duration,
    diffs_tx: watch::Sender<Vec<CheckoutDiff>>,
    diff_summaries_tx: watch::Sender<Vec<CheckoutDiff>>,
    statuses_tx: watch::Sender<Vec<zuse_protocol::CheckoutGitStatus>>,
    /// chat_id → turn-start tree (see [`TurnSnapshot`]).
    turn_trees: Mutex<HashMap<String, TurnSnapshot>>,
    turn_gates: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// chat_id → tree at the start of the turn now running, for its saved end
    /// (see [`restore`]). Unlike `turn_trees`, a steer does not replace it.
    turn_starts: Mutex<HashMap<String, TurnSnapshot>>,
    /// chat_id → held while its saved turns are written or read. Taken after
    /// the turn gate, so packing never holds up the next prompt.
    history_gates: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Monotonic per-chat turn capture generation so a superseded background
    /// `persist_latest` never overwrites a newer turn's saved record.
    turn_gens: Mutex<HashMap<String, u64>>,
    /// Serializes per-chat `persist_latest` / `forget_saved` disk writes.
    persist_gates: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// The tasks hold `Weak` refs, but an in-flight iteration holds an
    /// upgraded Arc — the token cuts it so no sidecar HTTP outlives shutdown.
    cancel: CancellationToken,
    supervisor: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// chat_id → viewer interest; see [`CheckoutDiffSync::retain_chat`].
    interest: Mutex<HashMap<String, Interest>>,
    /// How long released interest keeps an archived chat tracked.
    interest_linger: Duration,
    /// Wakes the supervisor to reconcile when an archived chat's interest
    /// starts or lapses.
    interest_changed: Arc<Notify>,
    /// Serializes discards, whether or not their checkout has an entry: an
    /// entry can appear between the lookup and the lock, and two discards of
    /// one root must never interleave. File-system watchers and read-only
    /// captures may still run concurrently.
    discard_lock: tokio::sync::Mutex<()>,
    /// Bounds concurrent blocking watcher registrations across checkouts on
    /// startup bursts.
    watch_setup_gate: Arc<tokio::sync::Semaphore>,
}

#[derive(Default)]
struct Interest {
    holders: usize,
    /// When `holders` last fell to zero; interest lingers `interest_linger`.
    released_at: Option<Instant>,
}

/// Keeps a chat tracked by diff sync while alive, even if archived. See
/// [`CheckoutDiffSync::retain_chat`].
pub struct ChatInterest {
    inner: Weak<DiffSyncInner>,
    chat_id: String,
}

impl Drop for ChatInterest {
    fn drop(&mut self) {
        let Some(inner) = self.inner.upgrade() else {
            return;
        };
        {
            let mut interest = lock(&inner.interest);
            let Some(state) = interest.get_mut(&self.chat_id) else {
                return;
            };
            state.holders = state.holders.saturating_sub(1);
            if state.holders > 0 {
                return;
            }
            state.released_at = Some(Instant::now());
        }
        // Only an archived chat's entry depends on interest; reconcile once the
        // linger runs out so its checkout is released.
        if is_archived_here(&inner, &self.chat_id)
            && let Ok(runtime) = tokio::runtime::Handle::try_current()
        {
            let notify = inner.interest_changed.clone();
            let linger = inner.interest_linger;
            runtime.spawn(async move {
                tokio::time::sleep(linger + Duration::from_millis(50)).await;
                notify.notify_one();
            });
        }
    }
}

fn is_archived_here(inner: &DiffSyncInner, chat_id: &str) -> bool {
    inner
        .workspace
        .watch_chats()
        .borrow()
        .iter()
        .any(|chat| chat.id == chat_id && chat.archived && chat.device_id == inner.device_id)
}

/// Chats with live or lingering interest; prunes lapsed records.
fn interested_chats(inner: &DiffSyncInner) -> HashSet<String> {
    let mut interest = lock(&inner.interest);
    interest.retain(|_, state| {
        state.holders > 0
            || state
                .released_at
                .is_some_and(|at| at.elapsed() < inner.interest_linger)
    });
    interest.keys().cloned().collect()
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone)]
pub struct CheckoutDiffSync {
    inner: Arc<DiffSyncInner>,
}

impl CheckoutDiffSync {
    /// Build and start the sync loop: follows the workspace chat watch and runs the
    /// 2-minute repair tick. Requires a tokio runtime.
    pub fn start(
        repos: Repos,
        workspace: WorkspaceHost,
        device_id: &str,
        edge: Option<EdgeConfig>,
    ) -> Self {
        // Grace = one repair interval: an entry must survive at least one full
        // fresh revalidation pass before reconcile may tear it down.
        Self::start_with_orphan_grace(repos, workspace, device_id, edge, REPAIR_INTERVAL)
    }

    /// [`CheckoutDiffSync::start`] with an explicit orphan grace — test hook so
    /// removal-after-grace is exercisable without waiting out [`REPAIR_INTERVAL`].
    #[doc(hidden)]
    pub fn start_with_orphan_grace(
        repos: Repos,
        workspace: WorkspaceHost,
        device_id: &str,
        edge: Option<EdgeConfig>,
        orphan_grace: Duration,
    ) -> Self {
        Self::start_with_timings(
            repos,
            workspace,
            device_id,
            edge,
            orphan_grace,
            INTEREST_LINGER,
        )
    }

    /// [`CheckoutDiffSync::start_with_orphan_grace`] plus an explicit interest
    /// linger — test hook for archived-chat interest release.
    #[doc(hidden)]
    pub fn start_with_timings(
        repos: Repos,
        workspace: WorkspaceHost,
        device_id: &str,
        edge: Option<EdgeConfig>,
        orphan_grace: Duration,
        interest_linger: Duration,
    ) -> Self {
        let (diffs_tx, _) = watch::channel(Vec::new());
        turn_snapshot::sweep_saved(repos.data_dir());
        turn_snapshot::sweep_stale_stores(repos.data_dir());
        turn_snapshot::history::sweep(repos.data_dir());
        let sync = Self {
            inner: Arc::new(DiffSyncInner {
                repos,
                workspace: workspace.clone(),
                device_id: device_id.to_string(),
                edge,
                http: reqwest::Client::builder()
                    .connect_timeout(Duration::from_secs(10))
                    .timeout(Duration::from_secs(60))
                    .build()
                    .unwrap_or_else(|_| reqwest::Client::new()),
                entries: Mutex::new(HashMap::new()),
                reconcile_gate: tokio::sync::Mutex::new(()),
                identities: Mutex::new(HashMap::new()),
                orphan_grace,
                diffs_tx,
                diff_summaries_tx: watch::channel(Vec::new()).0,
                statuses_tx: watch::channel(Vec::new()).0,
                turn_trees: Mutex::new(HashMap::new()),
                turn_starts: Mutex::new(HashMap::new()),
                history_gates: Mutex::new(HashMap::new()),
                turn_gates: Mutex::new(HashMap::new()),
                turn_gens: Mutex::new(HashMap::new()),
                persist_gates: Mutex::new(HashMap::new()),
                cancel: CancellationToken::new(),
                supervisor: Mutex::new(None),
                interest: Mutex::new(HashMap::new()),
                interest_linger,
                interest_changed: Arc::new(Notify::new()),
                discard_lock: tokio::sync::Mutex::new(()),
                watch_setup_gate: Arc::new(tokio::sync::Semaphore::new(4)),
            }),
        };
        let task = tokio::spawn(diff_sync_task(
            Arc::downgrade(&sync.inner),
            workspace.watch_chats(),
            sync.inner.interest_changed.clone(),
            sync.inner.cancel.clone(),
        ));
        *lock(&sync.inner.supervisor) = Some(task);
        sync
    }

    /// Stop the sync graph and wait for the supervisor to exit. Per-entry
    /// tasks observe the same token, so an in-flight `sync_entry` drops its
    /// sidecar POST instead of finishing it under a replaced runtime.
    /// Idempotent.
    pub async fn shutdown(&self) {
        self.inner.cancel.cancel();
        let task = lock(&self.inner.supervisor).take();
        if let Some(task) = task {
            let _ = task.await;
        }
    }

    /// `WatchCheckoutDiffs` source: every tracked checkout's latest diff.
    pub fn watch_diffs(&self) -> watch::Receiver<Vec<CheckoutDiff>> {
        self.inner.diffs_tx.subscribe()
    }

    /// Patch-free totals are ready before the full review snapshot.
    pub(crate) fn watch_diff_summaries(&self) -> watch::Receiver<Vec<CheckoutDiff>> {
        self.inner.diff_summaries_tx.subscribe()
    }

    /// Consumers filter this shared cache; subscribing never starts another Git scan.
    pub fn watch_git_statuses(&self) -> watch::Receiver<Vec<zuse_protocol::CheckoutGitStatus>> {
        self.inner.statuses_tx.subscribe()
    }

    /// Regroup this device's chats by checkout identity, then (re)build watchers.
    /// Public for tests (the background task calls it on every chat change).
    pub async fn reconcile_now(&self) {
        let chats = self.inner.workspace.watch_chats().borrow().clone();
        reconcile(&self.inner, chats, false).await;
    }

    /// Repair-tick path for tests: fresh identity revalidation, then kick every
    /// tracked checkout.
    #[doc(hidden)]
    pub async fn repair_now(&self) {
        let chats = self.inner.workspace.watch_chats().borrow().clone();
        reconcile(&self.inner, chats, true).await;
        self.sync_all();
    }

    /// Tracked checkout roots, each with its count of live fs watches — test
    /// hook (watches attach asynchronously after an entry is added).
    #[doc(hidden)]
    pub fn tracked_checkouts(&self) -> Vec<(PathBuf, usize)> {
        let mut tracked: Vec<(PathBuf, usize)> = lock(&self.inner.entries)
            .values()
            .map(|entry| {
                let live = lock(&entry.watchers)
                    .iter()
                    .filter(|w| w.handle.is_live())
                    .count();
                (entry.identity.root.clone(), live)
            })
            .collect();
        tracked.sort();
        tracked
    }

    /// Keep `chat_id` tracked while the returned guard lives — even when the
    /// chat is archived. Archived chats otherwise cost nothing (no entry,
    /// watch, capture or sidecar), but an archived chat someone has open must
    /// still show its checkout's live diff, accept a discard, and get its
    /// `checkoutId` stamped. The engine holds one guard per open transcript
    /// stream; released interest lingers [`INTEREST_LINGER`].
    pub fn retain_chat(&self, chat_id: &str) -> ChatInterest {
        let first = {
            let mut interest = lock(&self.inner.interest);
            let state = interest.entry(chat_id.to_string()).or_default();
            state.holders += 1;
            let lapsed = state
                .released_at
                .take()
                .is_none_or(|at| at.elapsed() >= self.inner.interest_linger);
            state.holders == 1 && lapsed
        };
        // Non-archived chats are tracked anyway — no reconcile needed.
        if first && is_archived_here(&self.inner, chat_id) {
            self.inner.interest_changed.notify_one();
        }
        ChatInterest {
            inner: Arc::downgrade(&self.inner),
            chat_id: chat_id.to_string(),
        }
    }

    /// Kick an immediate sync of every tracked checkout (repair-tick path).
    pub fn sync_all(&self) {
        for entry in lock(&self.inner.entries).values() {
            let _ = entry.kick_tx.send(());
        }
    }

    /// Capture before delivery can modify files. Failures invalidate the previous
    /// base; showing two turns together would misrepresent the user's changes.
    /// `fresh`: no turn is running, so a start still noted belongs to a prompt
    /// that was never delivered.
    pub async fn note_turn_start(&self, chat_id: &str, cwd: &str, fresh: bool) {
        let inner = &self.inner;
        let gate = lock(&inner.turn_gates)
            .entry(chat_id.to_owned())
            .or_default()
            .clone();
        let _capture = gate.lock().await;
        if fresh {
            lock(&inner.turn_starts).remove(chat_id);
        }
        let my_gen = {
            let mut gens = lock(&inner.turn_gens);
            let next = gens.get(chat_id).copied().unwrap_or(0).wrapping_add(1);
            gens.insert(chat_id.to_owned(), next);
            next
        };
        let previous = {
            let mut trees = lock(&inner.turn_trees);
            trees.remove(chat_id).or_else(|| {
                turn_snapshot::load_saved(inner.repos.data_dir(), chat_id)
                    .ok()
                    .flatten()
            })
        };
        let identity = {
            let cached = lock(&inner.identities).get(cwd).cloned();
            match cached {
                Some(identity) => Ok(identity),
                None => inner.repos.checkout_identity(Path::new(cwd)).await,
            }
        };
        let at = chrono::Utc::now();
        let captured = match identity {
            Ok(identity) => snapshot_tree(&inner.repos, &identity.root)
                .await
                .map(|tree| (identity.root, tree)),
            Err(error) => Err(error),
        };
        match captured {
            Ok((root, tree)) => {
                lock(&inner.turn_starts)
                    .entry(chat_id.to_owned())
                    .or_insert_with(|| TurnSnapshot {
                        root: root.clone(),
                        tree: tree.clone(),
                        at,
                    });
                // If the working tree is identical to the already-persisted
                // snapshot for this chat, reuse its pack directly with zero
                // disk I/O or repacking.
                if let Some(prev) = previous.as_ref()
                    && prev.root == root
                    && prev.tree.is_persistent()
                    && prev.tree.tree() == tree.tree()
                    && !prev.tree.has_skipped()
                    && !tree.has_skipped()
                {
                    lock(&inner.turn_trees).insert(
                        chat_id.to_owned(),
                        TurnSnapshot {
                            root,
                            tree: prev.tree.clone(),
                            at,
                        },
                    );
                    return;
                }
                if let Err(error) = turn_snapshot::forget_saved(inner.repos.data_dir(), chat_id) {
                    tracing::debug!(chat = %chat_id, %error, "diff-sync: could not invalidate turn metadata");
                    return;
                }
                if let Some(previous) = previous {
                    previous.tree.retire();
                }
                lock(&inner.turn_trees).insert(
                    chat_id.to_owned(),
                    TurnSnapshot {
                        root: root.clone(),
                        tree: tree.clone(),
                        at,
                    },
                );
                // Persist the self-contained restart pack asynchronously so
                // `git pack-objects` + `fsync` never block prompt delivery.
                let inner_bg = Arc::clone(&self.inner);
                let chat_bg = chat_id.to_owned();
                let persist_gate = lock(&inner.persist_gates)
                    .entry(chat_bg.clone())
                    .or_default()
                    .clone();
                tokio::spawn(async move {
                    let _persist = persist_gate.lock().await;
                    if lock(&inner_bg.turn_gens).get(&chat_bg).copied() != Some(my_gen) {
                        return;
                    }
                    match tree
                        .persist_latest(inner_bg.repos.data_dir(), &chat_bg, &root, at)
                        .await
                    {
                        Ok(persisted) => {
                            let is_current =
                                lock(&inner_bg.turn_gens).get(&chat_bg).copied() == Some(my_gen);
                            if is_current {
                                lock(&inner_bg.turn_trees).insert(
                                    chat_bg,
                                    TurnSnapshot {
                                        root,
                                        tree: persisted,
                                        at,
                                    },
                                );
                            } else {
                                persisted.retire();
                            }
                        }
                        Err(error) => {
                            tracing::debug!(chat = %chat_bg, %error, "diff-sync: background turn snapshot persistence unavailable");
                        }
                    }
                });
            }
            Err(error) => {
                let _ = turn_snapshot::forget_saved(inner.repos.data_dir(), chat_id);
                if let Some(previous) = previous {
                    previous.tree.retire();
                }
                tracing::debug!(chat = %chat_id, %error, "diff-sync: turn snapshot unavailable");
            }
        }
    }

    /// Load lazily so profiles with many old chats do not eagerly retain metadata.
    pub fn turn_snapshot(&self, chat_id: &str) -> Option<TurnSnapshot> {
        let mut trees = lock(&self.inner.turn_trees);
        if let Some(snapshot) = trees.get(chat_id) {
            return Some(snapshot.clone());
        }
        match turn_snapshot::load_saved(self.inner.repos.data_dir(), chat_id) {
            Ok(Some(snapshot)) => {
                trees.insert(chat_id.to_owned(), snapshot.clone());
                Some(snapshot)
            }
            Ok(None) => None,
            Err(error) => {
                tracing::debug!(chat = %chat_id, %error, "diff-sync: latest-turn metadata unavailable");
                None
            }
        }
    }

    /// Discard the complete uncommitted state of a checkout after verifying
    /// that the UI acted on the latest full snapshot. A checkout without an
    /// entry (e.g. only archived chats, interest not yet reconciled) is
    /// discarded directly; there is just no live diff to republish.
    pub async fn discard_working_tree(
        &self,
        identity: &CheckoutIdentity,
        expected_checksum: &str,
    ) -> Result<DiffSnapshot, EngineError> {
        let entry = lock(&self.inner.entries).get(&identity.id).cloned();
        let inner = self.inner.clone();
        let expected_checksum = expected_checksum.to_owned();
        let Some(entry) = entry else {
            let root = identity.root.clone();
            return tokio::spawn(async move {
                let _guard = inner.discard_lock.lock().await;
                discard_working_tree(&inner.repos, &root, &expected_checksum).await
            })
            .await
            .map_err(|error| EngineError::Other(format!("discard task failed: {error}")))?;
        };
        // Own task: a started discard always runs to completion even if the
        // RPC caller goes away, and the nested git captures start from a fresh
        // worker stack instead of stacking on the RPC dispatcher's frames
        // (which overflowed the 2 MiB worker stack in debug builds).
        tokio::spawn(async move {
            let _guard = inner.discard_lock.lock().await;
            let result =
                discard_working_tree(&inner.repos, &entry.identity.root, &expected_checksum).await;

            // Publish immediately instead of waiting for the watcher debounce.
            // The watcher kick remains useful if an external writer races this
            // operation after the final capture.
            let _ = sync_entry(&inner, &entry).await;
            let _ = entry.kick_tx.send(());
            result
        })
        .await
        .map_err(|error| EngineError::Other(format!("discard task failed: {error}")))?
    }
}

// ---------------------------------------------------------------------------
// Reconcile: chats ⇄ checkout entries
// ---------------------------------------------------------------------------

/// Resolve `cwd` to its canonical checkout identity, preferring the memo.
///
/// [`Repos::checkout_identity`] spawns `git rev-parse` twice, and reconcile
/// runs on *every* workspace chat row change — including the `branch` and
/// `checkoutId` writes [`sync_entry`] itself makes. Resolving fresh on every
/// pass had two failure modes that combined into a runaway loop on a checkout
/// whose captures cost seconds of CPU:
///
/// 1. every publish fanned out into a storm of `git` spawns (fd pressure);
/// 2. one transient spawn failure (e.g. EMFILE) made the chat ungroupable, so
///    reconcile tore its entry down and re-added it on the next pass — and
///    every re-add kicks a full capture, whose row writes trigger the next
///    reconcile. Back-to-back `git diff` forever, on an idle tree.
///
/// So: chat-watch reconciles reuse the memo (no git at all), the repair tick
/// revalidates (`fresh`), and a failed fresh resolve keeps the memo unless the
/// directory is actually gone.
async fn resolve_identity(
    inner: &Arc<DiffSyncInner>,
    cwd: &str,
    fresh: bool,
) -> Option<CheckoutIdentity> {
    if !fresh && let Some(identity) = lock(&inner.identities).get(cwd).cloned() {
        return Some(identity);
    }
    match inner.repos.checkout_identity(Path::new(cwd)).await {
        Ok(identity) => {
            lock(&inner.identities).insert(cwd.to_string(), identity.clone());
            Some(identity)
        }
        Err(err) => {
            if !Path::new(cwd).exists() {
                lock(&inner.identities).remove(cwd);
                tracing::debug!(cwd = %cwd, error = %err, "diff-sync: checkout gone");
                return None;
            }
            let cached = lock(&inner.identities).get(cwd).cloned();
            match &cached {
                Some(_) => tracing::debug!(cwd = %cwd, error = %err,
                    "diff-sync: identity resolve failed; keeping memoized identity"),
                None => tracing::debug!(cwd = %cwd, error = %err, "diff-sync: not a checkout"),
            }
            cached
        }
    }
}

async fn reconcile(inner: &Arc<DiffSyncInner>, chats: Vec<Chat>, fresh: bool) {
    // One pass at a time — see `reconcile_gate`.
    let _gate = inner.reconcile_gate.lock().await;
    // Group this device's cwd-bearing chats by canonical checkout identity.
    let mut groups: HashMap<String, (CheckoutIdentity, Vec<Chat>)> = HashMap::new();
    // Dedupe resolution within this pass — many chats share one checkout.
    let mut resolved: HashMap<String, Option<CheckoutIdentity>> = HashMap::new();
    // This device's archived chats nobody has open: never grouped (no entry,
    // watcher, capture or sidecar), and an entry left holding only these is
    // dropped below. An archived chat with a viewer is grouped like any other.
    let interested = interested_chats(inner);
    let mut archived: HashSet<String> = HashSet::new();
    for chat in chats {
        if chat.device_id != inner.device_id {
            continue;
        }
        if chat.archived && !interested.contains(&chat.id) {
            archived.insert(chat.id);
            continue;
        }
        let Some(cwd) = chat.cwd.clone() else {
            continue;
        };
        let identity = match resolved.get(&cwd) {
            Some(identity) => identity.clone(),
            None => {
                let identity = resolve_identity(inner, &cwd, fresh).await;
                resolved.insert(cwd.clone(), identity.clone());
                identity
            }
        };
        let Some(identity) = identity else {
            continue;
        };
        // Stamp the row's checkoutId so every device groups this chat correctly.
        if chat.checkout_id.as_deref() != Some(identity.id.as_str())
            && let Err(err) = inner.workspace.set_chat_checkout(&chat.id, &identity.id)
        {
            tracing::debug!(chat = %chat.id, error = %err, "diff-sync: checkoutId write failed");
        }
        groups
            .entry(identity.id.clone())
            .or_insert_with(|| (identity, Vec::new()))
            .1
            .push(chat);
    }
    // A turn snapshot holds an object store on disk: keep it only for chats
    // that can still show "Latest turn". Judged on the current rows, not this
    // pass's (possibly older) list, so a chat created meanwhile keeps its own.
    {
        let current = inner.workspace.watch_chats();
        let current = current.borrow();
        let live: HashSet<&str> = current
            .iter()
            .filter(|chat| !chat.archived || interested.contains(&chat.id))
            .map(|chat| chat.id.as_str())
            .collect();
        lock(&inner.turn_trees).retain(|chat_id, _| live.contains(chat_id.as_str()));
        lock(&inner.turn_starts).retain(|chat_id, _| live.contains(chat_id.as_str()));
    }

    // Close entries whose checkout has had no chats for a full grace period;
    // drop their published diff. A single pass that misses a checkout only
    // *marks* it — teardown is expensive to undo (re-add kicks a capture), so
    // absence must be sustained before we act on it. Archiving is not a flap:
    // an entry whose every chat is now an archived row goes immediately.
    let removed: Vec<String> = {
        let now = std::time::Instant::now();
        let mut entries = lock(&inner.entries);
        let mut removed = Vec::new();
        for (id, entry) in entries.iter() {
            if groups.contains_key(id) {
                let was_orphaned = lock(&entry.orphaned_since).take().is_some();
                if was_orphaned && entry.skipped_while_orphaned.swap(false, Ordering::AcqRel) {
                    let _ = entry.kick_tx.send(()); // catch up on what we skipped
                }
                continue;
            }
            let archived_away = {
                let held = lock(&entry.chats);
                !held.is_empty() && held.iter().all(|chat| archived.contains(&chat.id))
            };
            if archived_away {
                removed.push(id.clone());
                continue;
            }
            let mut orphaned = lock(&entry.orphaned_since);
            match *orphaned {
                None => *orphaned = Some(now),
                Some(since) if now.duration_since(since) >= inner.orphan_grace => {
                    removed.push(id.clone());
                }
                Some(_) => {}
            }
        }
        for id in &removed {
            entries.remove(id); // dropping the entry drops watchers + ends its task
        }
        removed
    };
    if !removed.is_empty() {
        publish_watch(inner);
    }

    // Update surviving entries; add new ones (initial sync kicked on add).
    for (checkout_id, (identity, chats)) in groups {
        let existing = lock(&inner.entries).get(&checkout_id).cloned();
        match existing {
            Some(entry) => {
                let has_new = {
                    let mut held = lock(&entry.chats);
                    let previous: HashSet<String> = held.iter().map(|c| c.id.clone()).collect();
                    let has_new = chats.iter().any(|c| !previous.contains(&c.id));
                    *held = chats;
                    has_new
                };
                if has_new {
                    let _ = entry.kick_tx.send(()); // new chat needs a sidecar now
                }
            }
            None => add_entry(inner, identity, chats),
        }
    }
}

/// True if `root`'s directory tree exceeds [`MAX_WATCH_DIRS`] — the signal that
/// a live recursive watch would cost more than it's worth. Bounded BFS: stops
/// the moment the budget is blown (never walks a whole node_modules), skips
/// symlinks (a symlinked dep cycle must not send this into a spin), and treats
/// unreadable dirs as leaves. `.git` internal churn is real diff signal, so it
/// counts toward the budget rather than being skipped.
fn exceeds_watch_budget(root: &Path) -> bool {
    crate::fs_watch::WATCH_USES_PER_DIR_LIMIT
        && crate::fs_watch::exceeds_watch_budget(root, MAX_WATCH_DIRS)
}

/// Which paths a checkout's entry live-watches.
///
/// A recursive `notify` watch installs one OS watch per subdirectory and has
/// no way to prune subtrees. On a checkout carrying big dependency trees
/// (node_modules, target/, vendored deps) that is tens of thousands of
/// watches: the watcher thread pegs a core just maintaining them — even with
/// the tree completely idle — which starved a real device's whole async
/// runtime (presence heartbeats and IPC stalled; it showed permanently
/// offline). So the worktree root is only watched when it fits
/// [`MAX_WATCH_DIRS`].
///
/// An over-budget root still gets its GIT DIR watched (a bounded tree —
/// objects fanout + refs): commits, index moves, and branch switches then
/// refresh the diff instantly, and raw working-tree edits use polling.
/// Linked worktrees keep
/// their git dir outside the root, so it rides along whenever the root's
/// watch doesn't already cover it.
pub(crate) fn watch_targets(identity: &CheckoutIdentity) -> Vec<PathBuf> {
    let mut targets = Vec::new();
    let root_fits = !exceeds_watch_budget(&identity.root);
    if root_fits {
        targets.push(identity.root.clone());
    } else {
        tracing::info!(path = %identity.root.display(),
            "diff-sync: tree too large to watch live; watching the git dir, edits use polling");
    }
    let git_covered = root_fits && identity.git_dir.starts_with(&identity.root);
    if !git_covered && !exceeds_watch_budget(&identity.git_dir) {
        targets.push(identity.git_dir.clone());
    }
    targets
}

fn add_entry(inner: &Arc<DiffSyncInner>, identity: CheckoutIdentity, chats: Vec<Chat>) {
    let (kick_tx, kick_rx) = mpsc::unbounded_channel();
    let entry = Arc::new(CheckoutEntry {
        identity,
        chats: Mutex::new(chats),
        checksum: Mutex::new(None),
        orphaned_since: Mutex::new(None),
        skipped_while_orphaned: AtomicBool::new(false),
        kick_tx: kick_tx.clone(),
        watchers: Mutex::new(Vec::new()),
    });
    lock(&inner.entries).insert(entry.identity.id.clone(), entry.clone());
    tokio::spawn(entry_task(
        Arc::downgrade(inner),
        Arc::downgrade(&entry),
        kick_rx,
        inner.cancel.clone(),
    ));
    let _ = kick_tx.send(()); // initial snapshot — must not wait for watchers

    // Watcher setup is genuinely blocking: the budget walk reads up to
    // MAX_WATCH_DIRS directory entries and FSEvents stream registration stalls
    // for seconds when fseventsd is contended. Doing it inline starved the whole
    // runtime (workspace watches, presence) whenever entries were (re)built, so
    // it runs on the blocking pool and attaches to the entry when ready. Events
    // occurring before attachment are covered by the initial sync; the hub's
    // rescan when each watch goes live closes the capture→attach gap.
    let weak = Arc::downgrade(&entry);
    let gate = Arc::clone(&inner.watch_setup_gate);
    let cancel = inner.cancel.clone();
    tokio::spawn(async move {
        let permit = tokio::select! {
            _ = cancel.cancelled() => return,
            permit = gate.acquire_owned() => match permit {
                Ok(permit) => permit,
                Err(_) => return,
            },
        };
        let _ = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let Some(entry) = weak.upgrade() else {
                return; // entry removed before watchers were ready
            };
            let watchers = build_watchers(&FsWatchHub::global(), &entry.identity, &kick_tx);
            *lock(&entry.watchers) = watchers;
        })
        .await;
    });
}

/// Recursive watches on the worktree root (budget permitting) and the git
/// dir — HEAD/index churn and file edits both land here. Registered on the
/// shared [`FsWatchHub`], so a checkout costs OS watches but no thread of its
/// own; the hub's rescan signals (watch went live, events possibly lost) kick
/// like any change. Failures are fine: the initial + repair sync still keep
/// the snapshot correct. Blocking (budget walk) — call from the blocking pool.
fn build_watchers(
    hub: &Arc<FsWatchHub>,
    identity: &CheckoutIdentity,
    kick_tx: &mpsc::UnboundedSender<()>,
) -> Vec<CheckoutWatch> {
    let mut watchers = Vec::new();
    for target in watch_targets(identity) {
        let tx = kick_tx.clone();
        let watch_root = target.clone();
        watchers.push(CheckoutWatch {
            path: target.clone(),
            handle: hub.watch(&target, notify::RecursiveMode::Recursive, move |event| {
                if is_checkout_change(&watch_root, event) {
                    let _ = tx.send(());
                }
            }),
        });
    }
    watchers
}

/// Whether a path event under `watch_root` belongs solely to ignored build,
/// cache, or internal Git housekeeping files that cannot change the diff.
fn is_ignored_watch_path(watch_root: &Path, path: &Path) -> bool {
    let rel = path.strip_prefix(watch_root).unwrap_or(path);
    let components: Vec<&str> = rel
        .components()
        .filter_map(|component| match component {
            Component::Normal(part) => part.to_str(),
            _ => None,
        })
        .collect();
    if components.iter().any(|part| {
        matches!(
            *part,
            "node_modules"
                | "target"
                | ".next"
                | ".nuxt"
                | ".svelte-kit"
                | ".turbo"
                | ".cache"
                | "__pycache__"
                | ".pytest_cache"
                | ".mypy_cache"
                | ".ruff_cache"
                | ".venv"
                | "venv"
                | ".parcel-cache"
                | ".gradle"
                | "DerivedData"
                | ".DS_Store"
        )
    }) {
        return true;
    }

    let watch_root_is_git = watch_root
        .components()
        .any(|component| matches!(component, Component::Normal(part) if part == ".git"));
    let git_sub = if watch_root_is_git {
        Some(components.as_slice())
    } else {
        components
            .iter()
            .position(|part| *part == ".git")
            .map(|idx| &components[idx + 1..])
    };
    if let Some(git_sub) = git_sub {
        if git_sub.is_empty() {
            return false;
        }
        if git_sub.last().is_some_and(|last| last.ends_with(".lock")) {
            return true;
        }
        let first = if git_sub.len() >= 3 && git_sub[0] == "worktrees" {
            git_sub[2]
        } else {
            git_sub[0]
        };
        return matches!(
            first,
            "objects" | "logs" | "hooks" | "rr-cache" | "fsmonitor--daemon"
        );
    }
    false
}

/// Whether a watch event can change the checkout's diff. Opens and reads are
/// not changes — and the sync's own git runs open files under both watched
/// roots, so kicking on them would re-sync every checkout forever. A write
/// still arrives as a modify event before its close.
fn is_checkout_change(watch_root: &Path, event: &notify::Event) -> bool {
    if matches!(event.kind, notify::EventKind::Access(_)) {
        return false;
    }
    if event.need_rescan() || event.paths.is_empty() {
        return true;
    }
    event
        .paths
        .iter()
        .any(|path| !is_ignored_watch_path(watch_root, path))
}

/// Per-checkout task: trailing-debounce fs kicks, then compute + publish. Runs
/// syncs sequentially — kicks during a sync accumulate and trigger another pass.
async fn entry_task(
    inner: Weak<DiffSyncInner>,
    entry: Weak<CheckoutEntry>,
    mut kick_rx: mpsc::UnboundedReceiver<()>,
    cancel: CancellationToken,
) {
    let mut last_capture: Option<Duration> = None;
    let mut poll_interval = UNWATCHED_POLL_INTERVAL;
    let mut next_poll = tokio::time::Instant::now() + poll_interval;
    loop {
        let mut from_poll = false;
        tokio::select! {
            _ = cancel.cancelled() => return,
            kick = kick_rx.recv() => {
                if kick.is_none() {
                    return;
                }
                poll_interval = UNWATCHED_POLL_INTERVAL;
                // Bound trailing debounce so continuous build activity cannot
                // indefinitely postpone the initial snapshot or later updates.
                if let Some(last_capture) = last_capture {
                    let debounce = (last_capture * 2).clamp(WATCH_DEBOUNCE_MIN, WATCH_DEBOUNCE);
                    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
                    loop {
                        let quiet = (tokio::time::Instant::now() + debounce).min(deadline);
                        tokio::select! {
                            _ = cancel.cancelled() => return,
                            _ = tokio::time::sleep_until(quiet) => break,
                            kick = kick_rx.recv() => {
                                if kick.is_none() { return; }
                                if tokio::time::Instant::now() >= deadline { break; }
                            }
                        }
                    }
                }
            }
            _ = tokio::time::sleep_until(next_poll) => {
                let Some(entry) = entry.upgrade() else { return };
                if !needs_polling(&entry.identity, &lock(&entry.watchers)) {
                    poll_interval = UNWATCHED_POLL_INTERVAL;
                    next_poll = tokio::time::Instant::now() + UNWATCHED_POLL_MAX_INTERVAL;
                    continue;
                }
                from_poll = true;
            }
        }
        let (Some(inner), Some(entry)) = (inner.upgrade(), entry.upgrade()) else {
            return;
        };
        // No chats (deleted / moved away; teardown pending the orphan grace):
        // nobody consumes this checkout's diff, so skip the capture — repair
        // ticks and fs churn included. Reconcile re-kicks if chats return.
        if lock(&entry.orphaned_since).is_some() {
            entry.skipped_while_orphaned.store(true, Ordering::Release);
            next_poll = tokio::time::Instant::now() + UNWATCHED_POLL_MAX_INTERVAL;
            continue;
        }
        // The upgraded Arc would let a sync outlive shutdown — race the token
        // so an in-flight sidecar POST is dropped, not completed.
        let started = Instant::now();
        let changed = tokio::select! {
            _ = cancel.cancelled() => return,
            changed = sync_entry(&inner, &entry) => changed,
        };
        last_capture = Some(started.elapsed());
        // Give expensive captures a full idle interval before polling again,
        // and back off unchanged unwatched polls to limit background churn.
        if from_poll && !changed {
            poll_interval = (poll_interval * 2).min(UNWATCHED_POLL_MAX_INTERVAL);
        } else {
            poll_interval = UNWATCHED_POLL_INTERVAL;
        }
        next_poll = tokio::time::Instant::now() + poll_interval;
    }
}

// ---------------------------------------------------------------------------
// Snapshot + publish
// ---------------------------------------------------------------------------

async fn sync_entry(inner: &Arc<DiffSyncInner>, entry: &Arc<CheckoutEntry>) -> bool {
    let mut changed = false;
    // File badges must not wait for patch generation or untracked file reads.
    let status = capture_git(
        &entry.identity.root,
        &[
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
        ],
        2 * 1024 * 1024,
    )
    .await;
    let status_available = status.is_ok();
    if let Ok(status) = &status {
        let (files, complete) = git_status::parse(&status.stdout, status.truncated);
        changed |= git_status::publish(inner, entry, files, complete);
    }
    let snapshot = match capture_scoped_diff_with_status(
        &inner.repos,
        &entry.identity.root,
        None,
        "working",
        status.ok(),
        Some((inner, entry)),
    )
    .await
    {
        Ok(snapshot) => snapshot,
        Err(err) => {
            tracing::debug!(checkout = %entry.identity.root.display(), error = %err,
                "diff-sync: capture failed");
            if !status_available {
                changed |= git_status::publish(inner, entry, Vec::new(), false);
            }
            return changed;
        }
    };

    if let Some((files, complete)) = &snapshot.git_status {
        changed |= git_status::publish(inner, entry, files.clone(), *complete);
    }
    if lock(&entry.checksum).as_deref() == Some(snapshot.checksum.as_str()) {
        return changed; // unchanged — publish nothing
    }
    *lock(&entry.checksum) = Some(snapshot.checksum.clone());

    let diff = CheckoutDiff {
        checkout_id: entry.identity.id.clone(),
        device_id: inner.device_id.clone(),
        cwd: entry.identity.root.to_string_lossy().to_string(),
        patch: snapshot.patch.clone(),
        files: snapshot.files.clone(),
        additions: snapshot.additions,
        deletions: snapshot.deletions,
        truncated: snapshot.truncated,
        checksum: snapshot.checksum.clone(),
        updated_at: chrono::Utc::now(),
    };
    {
        let entries = lock(&inner.entries);
        if !entries.contains_key(&entry.identity.id) {
            return false; // closed while computing
        }
    }
    publish_watch_with(inner, Some(diff));
    changed = true;

    // Latest-only sidecar to every syncing chat's session DO slot.
    let chats = lock(&entry.chats).clone();
    if let Some(edge) = &inner.edge {
        for chat in &chats {
            let sidecar = DiffSidecar {
                chat_id: chat.id.clone(),
                device_id: inner.device_id.clone(),
                checkout_path: entry.identity.root.to_string_lossy().to_string(),
                branch: Some(snapshot.branch.clone()),
                head_sha: snapshot.head_sha.clone(),
                patch: snapshot.patch.clone(),
                files: snapshot.files.clone(),
                additions: snapshot.additions,
                deletions: snapshot.deletions,
                truncated: snapshot.truncated,
                published_at: chrono::Utc::now().timestamp_millis(),
            };
            let url = format!("{}/diff/{}", edge.url.trim_end_matches('/'), chat.id);
            // Fresh bearer per request — never the boot-time snapshot.
            let Ok(bearer) = edge.bearer().await else {
                tracing::debug!(chat = %chat.id, "diff-sync: sidecar skipped (token unavailable)");
                continue;
            };
            let result = inner
                .http
                .post(&url)
                .bearer_auth(&bearer)
                .json(&sidecar)
                .send()
                .await;
            match result {
                Ok(response) if !response.status().is_success() => {
                    tracing::debug!(chat = %chat.id, status = %response.status(),
                        "diff-sync: sidecar publish rejected");
                }
                Err(err) => {
                    tracing::debug!(chat = %chat.id, error = %err, "diff-sync: sidecar publish failed");
                }
                Ok(_) => {}
            }
        }
    }
    changed
}

fn publish_diff_summary(inner: &DiffSyncInner, entry: &CheckoutEntry, capture: &DiffFiles) {
    let entries = lock(&inner.entries);
    if !entries
        .get(&entry.identity.id)
        .is_some_and(|live| std::ptr::eq(live.as_ref(), entry))
    {
        return;
    }
    inner.diff_summaries_tx.send_if_modified(|summaries| {
        match summaries.binary_search_by(|summary| summary.checkout_id.cmp(&entry.identity.id)) {
            Ok(index)
                if summaries[index].files == capture.files
                    && summaries[index].truncated == capture.truncated =>
            {
                false
            }
            position => {
                let summary = CheckoutDiff {
                    checkout_id: entry.identity.id.clone(),
                    device_id: inner.device_id.clone(),
                    cwd: entry.identity.root.to_string_lossy().into_owned(),
                    patch: String::new(),
                    files: capture.files.clone(),
                    additions: capture.additions,
                    deletions: capture.deletions,
                    truncated: capture.truncated,
                    checksum: crate::repos::hex(&Sha256::digest(capture.files_json.as_bytes())),
                    updated_at: chrono::Utc::now(),
                };
                match position {
                    Ok(index) => summaries[index] = summary,
                    Err(index) => summaries.insert(index, summary),
                }
                true
            }
        }
    });
}

/// Re-emit the watch channel from the current entries' cached diffs, replacing (or
/// inserting) `updated`.
fn publish_watch_with(inner: &Arc<DiffSyncInner>, updated: Option<CheckoutDiff>) {
    let live: HashSet<String> = lock(&inner.entries).keys().cloned().collect();
    inner.diffs_tx.send_modify(|diffs| {
        diffs.retain(|d| live.contains(&d.checkout_id));
        if let Some(updated) = updated {
            match diffs
                .iter_mut()
                .find(|d| d.checkout_id == updated.checkout_id)
            {
                Some(slot) => *slot = updated,
                None => diffs.push(updated),
            }
        }
        diffs.sort_by(|a, b| a.checkout_id.cmp(&b.checkout_id));
    });
}

fn publish_watch(inner: &Arc<DiffSyncInner>) {
    publish_watch_with(inner, None);
    let entries = lock(&inner.entries);
    inner.diff_summaries_tx.send_if_modified(|summaries| {
        let before = summaries.len();
        summaries.retain(|summary| entries.contains_key(&summary.checkout_id));
        before != summaries.len()
    });
    inner.statuses_tx.send_if_modified(|statuses| {
        let before = statuses.len();
        statuses.retain(|status| entries.contains_key(&status.checkout_id));
        before != statuses.len()
    });
}

/// Chat-watch follower + repair tick. Holds only weak handles so dropping the
/// service tears the loop down; the token ends it eagerly on shutdown.
async fn diff_sync_task(
    inner: Weak<DiffSyncInner>,
    mut chats_rx: watch::Receiver<Vec<Chat>>,
    interest_changed: Arc<Notify>,
    cancel: CancellationToken,
) {
    let mut repair = tokio::time::interval(REPAIR_INTERVAL);
    repair.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    repair.tick().await; // consume the immediate first tick
    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            changed = chats_rx.changed() => {
                if changed.is_err() {
                    break;
                }
                let Some(inner) = inner.upgrade() else { break };
                let chats = chats_rx.borrow_and_update().clone();
                // Memoized identities only: chat rows change constantly (the
                // sync itself writes them) and must never fan out into git.
                reconcile(&inner, chats, false).await;
            }
            // An archived chat gained its first viewer or its interest lapsed.
            _ = interest_changed.notified() => {
                let Some(inner) = inner.upgrade() else { break };
                let chats = chats_rx.borrow().clone();
                reconcile(&inner, chats, false).await;
            }
            _ = repair.tick() => {
                let Some(inner) = inner.upgrade() else { break };
                let chats = chats_rx.borrow().clone();
                // Fresh: revalidate every memoized identity against git.
                reconcile(&inner, chats, true).await;
                for entry in lock(&inner.entries).values() {
                    let _ = entry.kick_tx.send(());
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Diff capture (exposed for tests)
// ---------------------------------------------------------------------------

pub(crate) struct Capture {
    pub(crate) stdout: Vec<u8>,
    pub(crate) truncated: bool,
}

/// Run git capturing stdout under a hard byte ceiling — the child is killed once
/// the cap is hit, so an arbitrarily large repository diff never buffers fully.
///
/// Not an `async fn`: a wrapping future would add a poll frame, and a copy of
/// the 64 KiB read buffer, to every capture on the RPC worker's stack.
pub(crate) fn capture_git<'a, S: AsRef<OsStr>>(
    cwd: &'a Path,
    args: &'a [S],
    max_bytes: usize,
) -> impl Future<Output = Result<Capture, EngineError>> + 'a {
    capture_git_in(cwd, args, max_bytes, None)
}

/// [`capture_git`] that can also see a turn snapshot's objects, which exist
/// only in that snapshot's store.
async fn capture_git_in<S: AsRef<OsStr>>(
    cwd: &Path,
    args: &[S],
    max_bytes: usize,
    snapshot: Option<&TreeSnapshot>,
) -> Result<Capture, EngineError> {
    let mut cmd = tokio::process::Command::new("git");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.as_std_mut().creation_flags(0x08000000);
    }
    cmd.arg("-C").arg(cwd).args(args);
    if let Some(snapshot) = snapshot {
        snapshot.apply_to(&mut cmd);
    }
    // Read-only commands: a caller that gives up (a timed-out snapshot, a
    // dropped request) takes its git child down with it.
    cmd.kill_on_drop(true);
    cmd.stdin(std::process::Stdio::null());
    cmd.stdout(std::process::Stdio::piped());
    cmd.stderr(std::process::Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| EngineError::Other(format!("git spawn failed: {e}")))?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| EngineError::Other("git stdout unavailable".into()))?;
    let mut out: Vec<u8> = Vec::new();
    // Keep the read buffer out of nested async state: inline storage grows
    // every caller's future and can overflow a standard RPC worker's stack.
    let mut buf = vec![0u8; 64 * 1024];
    let mut truncated = false;
    loop {
        let n = stdout
            .read(&mut buf)
            .await
            .map_err(|e| EngineError::Other(format!("git read failed: {e}")))?;
        if n == 0 {
            break;
        }
        let remaining = max_bytes.saturating_sub(out.len());
        if n > remaining {
            out.extend_from_slice(&buf[..remaining]);
            truncated = true;
            let _ = child.start_kill();
            break;
        }
        out.extend_from_slice(&buf[..n]);
    }
    let output = child
        .wait_with_output()
        .await
        .map_err(|e| EngineError::Other(format!("git wait failed: {e}")))?;
    if !output.status.success() && !truncated {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let message = stderr.trim();
        return Err(EngineError::Other(if message.is_empty() {
            format!("git exited {}", output.status)
        } else {
            format!("git: {message}")
        }));
    }
    Ok(Capture {
        stdout: out,
        truncated,
    })
}

fn split_z(value: &[u8]) -> Vec<String> {
    value
        .split(|b| *b == 0)
        .filter(|part| !part.is_empty())
        .map(|part| String::from_utf8_lossy(part).to_string())
        .collect()
}

/// Git paths are arbitrary bytes on Unix, while the diff protocol exposes
/// paths as UTF-8 strings. Treat an unrepresentable path as a partial snapshot
/// so destructive actions cannot operate on a file the UI could not faithfully
/// display or checksum.
fn has_non_utf8_status_path(value: &[u8]) -> bool {
    let records: Vec<&[u8]> = value
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty())
        .collect();
    let mut i = 0usize;
    while i < records.len() {
        let record = records[i];
        i += 1;
        if record.len() < 3 || record[2] != b' ' {
            continue;
        }
        if std::str::from_utf8(&record[3..]).is_err() {
            return true;
        }
        if (record.starts_with(b"R") || record.starts_with(b"C")) && i < records.len() {
            if std::str::from_utf8(records[i]).is_err() {
                return true;
            }
            i += 1;
        }
    }
    false
}

fn parse_name_status(value: &[u8]) -> Vec<DiffFileSummary> {
    let fields = split_z(value);
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < fields.len() {
        let raw = fields[i].clone();
        i += 1;
        let code = raw.chars().next().unwrap_or('M');
        let Some(first) = fields.get(i).cloned() else {
            break;
        };
        i += 1;
        let renamed = code == 'R' || code == 'C';
        let second = if renamed {
            let s = fields.get(i).cloned();
            i += 1;
            s
        } else {
            None
        };
        let status = match code {
            'A' => "added",
            'D' => "deleted",
            'R' => "renamed",
            'C' => "copied",
            'U' => "unmerged",
            _ => "modified",
        };
        out.push(DiffFileSummary {
            path: second.clone().unwrap_or_else(|| first.clone()),
            old_path: second.is_some().then_some(first),
            status: status.to_string(),
            additions: 0,
            deletions: 0,
            binary: false,
        });
    }
    out
}

fn apply_numstat(files: &mut [DiffFileSummary], value: &[u8]) {
    // With -z, a rename record is `adds<TAB>dels<TAB><NUL>old<NUL>new<NUL>`.
    let mut records = value.split(|byte| *byte == 0);
    let mut counts = HashMap::with_capacity(files.len());
    while let Some(record) = records.next() {
        let mut columns = record.splitn(3, |byte| *byte == b'\t');
        let (Some(adds), Some(dels), Some(path)) = (columns.next(), columns.next(), columns.next())
        else {
            continue;
        };
        let path = if path.is_empty() {
            let Some(renamed) = records.nth(1) else {
                break;
            };
            renamed
        } else {
            path
        };
        let count = |bytes: &[u8]| {
            std::str::from_utf8(bytes)
                .ok()
                .and_then(|value| value.parse().ok())
                .unwrap_or(0)
        };
        counts.insert(
            String::from_utf8_lossy(path),
            (count(adds), count(dels), adds == b"-" || dels == b"-"),
        );
    }
    for file in files {
        if let Some((adds, dels, binary)) = counts.remove(file.path.as_str()) {
            file.additions = adds;
            file.deletions = dels;
            file.binary = binary;
        }
    }
}

fn quote_patch_path(path: &str) -> String {
    if path
        .chars()
        .any(|c| c.is_whitespace() || c == '"' || c == '\\')
    {
        serde_json::to_string(path).unwrap_or_else(|_| format!("\"{path}\""))
    } else {
        path.to_string()
    }
}

/// Synthesize a new-file hunk for an untracked file (git diff never shows them).
fn untracked_patch(path: &str, content: &str) -> String {
    let mut lines: Vec<&str> = content.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    let body: String = lines
        .iter()
        .map(|line| format!("+{line}"))
        .collect::<Vec<_>>()
        .join("\n");
    let a = quote_patch_path(&format!("a/{path}"));
    let b = quote_patch_path(&format!("b/{path}"));
    format!(
        "diff --git {a} {b}\nnew file mode 100644\n--- /dev/null\n+++ {b}\n@@ -0,0 +1,{} @@\n{body}\n",
        lines.len()
    )
}

fn validate_diff_path(path: &str) -> Result<&Path, EngineError> {
    let path = Path::new(path);
    if path.as_os_str().is_empty()
        || path.is_absolute()
        || path
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(EngineError::Other("diff path escapes checkout".into()));
    }
    Ok(path)
}

fn decode_diff_source(
    bytes: Vec<u8>,
) -> Result<(Option<String>, Option<String>, bool), EngineError> {
    if bytes.contains(&0) {
        return Ok((None, None, true));
    }
    let text = match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(_) => return Ok((None, None, true)),
    };
    let hash = crate::repos::hex(&Sha256::digest(text.as_bytes()));
    Ok((Some(text), Some(hash), false))
}

async fn read_worktree_source(root: &Path, path: &Path) -> Result<Capture, EngineError> {
    let canonical_root = tokio::fs::canonicalize(root)
        .await
        .map_err(|error| EngineError::Other(format!("canonical checkout: {error}")))?;
    let full = root.join(path);
    let metadata = tokio::fs::symlink_metadata(&full)
        .await
        .map_err(|error| EngineError::Other(format!("read diff file metadata: {error}")))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err(EngineError::Other(
            "diff source is not a regular checkout file".into(),
        ));
    }
    let canonical = tokio::fs::canonicalize(&full)
        .await
        .map_err(|error| EngineError::Other(format!("canonical diff file: {error}")))?;
    if !canonical.starts_with(&canonical_root) {
        return Err(EngineError::Other("diff source escapes checkout".into()));
    }
    if metadata.len() > MAX_DIFF_SOURCE_BYTES as u64 {
        return Ok(Capture {
            stdout: Vec::new(),
            truncated: true,
        });
    }
    let stdout = tokio::fs::read(&canonical)
        .await
        .map_err(|error| EngineError::Other(format!("read diff file: {error}")))?;
    Ok(Capture {
        stdout,
        truncated: false,
    })
}

async fn read_git_source(
    root: &Path,
    revision: &str,
    snapshot: Option<&TreeSnapshot>,
    path: &Path,
) -> Result<Capture, EngineError> {
    let spec = format!("{revision}:{}", path.to_string_lossy());
    capture_git_in(
        root,
        &["cat-file", "blob", &spec],
        MAX_DIFF_SOURCE_BYTES,
        snapshot,
    )
    .await
}

/// Read the exact old/new documents for one file in a previously captured diff.
/// Paths must come from that snapshot's file summary; callers still recheck the
/// snapshot checksum after this read to close the filesystem race.
pub async fn read_diff_file_text(
    root: &Path,
    base: &str,
    file: &DiffFileSummary,
) -> Result<DiffFileTextPair, EngineError> {
    read_diff_file_text_at(root, base, None, None, file).await
}

/// Read the exact old/new documents for one file in a diff between `base` and
/// an optional committed target. Without a target, the new source is the live
/// working tree; with one, both sources are immutable Git blobs. A `base` that
/// is a turn snapshot's tree needs that snapshot as `base_snapshot`: its
/// objects are not in the checkout.
pub(crate) async fn read_diff_file_text_at(
    root: &Path,
    base: &str,
    base_snapshot: Option<&TreeSnapshot>,
    target: Option<&str>,
    file: &DiffFileSummary,
) -> Result<DiffFileTextPair, EngineError> {
    let new_path = validate_diff_path(&file.path)?;
    let old_path = validate_diff_path(file.old_path.as_deref().unwrap_or(&file.path))?;

    let old = if file.status == "added" {
        None
    } else {
        Some(read_git_source(root, base, base_snapshot, old_path).await?)
    };
    let new = if file.status == "deleted" {
        None
    } else if let Some(target) = target {
        Some(read_git_source(root, target, None, new_path).await?)
    } else {
        Some(read_worktree_source(root, new_path).await?)
    };
    let truncated = old.as_ref().is_some_and(|source| source.truncated)
        || new.as_ref().is_some_and(|source| source.truncated);
    if truncated {
        return Ok(DiffFileTextPair {
            old_text: None,
            new_text: None,
            old_content_hash: None,
            new_content_hash: None,
            binary: false,
            truncated: true,
        });
    }
    let (old_text, old_content_hash, old_binary) = match old {
        Some(source) => decode_diff_source(source.stdout)?,
        None => (None, None, false),
    };
    let (new_text, new_content_hash, new_binary) = match new {
        Some(source) => decode_diff_source(source.stdout)?,
        None => (None, None, false),
    };
    let binary = old_binary || new_binary || file.binary;
    Ok(DiffFileTextPair {
        old_text: (!binary).then_some(old_text).flatten(),
        new_text: (!binary).then_some(new_text).flatten(),
        old_content_hash: (!binary).then_some(old_content_hash).flatten(),
        new_content_hash: (!binary).then_some(new_content_hash).flatten(),
        binary,
        truncated: false,
    })
}

/// Resolve the parent used as a commit diff's old side. Root commits compare
/// against Git's canonical empty tree.
pub(crate) async fn commit_diff_base(root: &Path, sha: &str) -> String {
    let parent_spec = format!("{sha}^");
    let parent = capture_git(root, &["rev-parse", "--verify", &parent_spec], 256)
        .await
        .map(|capture| String::from_utf8_lossy(&capture.stdout).trim().to_string())
        .unwrap_or_default();
    if parent.is_empty() {
        EMPTY_TREE_SHA.to_string()
    } else {
        parent
    }
}

pub async fn working_diff_base(root: &Path) -> Result<String, EngineError> {
    let head = capture_git(root, &["rev-parse", "--verify", "HEAD"], 256)
        .await
        .map(|capture| String::from_utf8_lossy(&capture.stdout).trim().to_string())
        .unwrap_or_default();
    Ok(if head.is_empty() {
        EMPTY_TREE_SHA.into()
    } else {
        head
    })
}

/// One bounded atomic snapshot: tracked diff vs HEAD (or the empty tree) with
/// renames, plus untracked files (via `git status --porcelain`, index untouched)
/// as synthesized new-file hunks. 3MiB patch cap with a `truncated` flag; sha256
/// checksum over branch ‖ head ‖ patch ‖ files ‖ truncated.
pub async fn capture_diff(repos: &Repos, root: &Path) -> Result<DiffSnapshot, EngineError> {
    capture_diff_against(repos, root, None).await
}

/// [`capture_diff`] with the diff base overridable: `None` keeps the
/// working-tree behavior (vs HEAD / the empty tree); `Some(committish)` diffs
/// the working tree against that base instead ("Branch changes" passes the
/// merge-base with the comparison ref). Untracked files synthesize as new
/// either way — they are new relative to any committed base.
pub async fn capture_diff_against(
    repos: &Repos,
    root: &Path,
    base_override: Option<&str>,
) -> Result<DiffSnapshot, EngineError> {
    capture_scoped_diff(repos, root, base_override, "working").await
}

/// Explicit index/worktree scopes used by native mobile review tabs.
pub async fn capture_scoped_diff(
    repos: &Repos,
    root: &Path,
    base_override: Option<&str>,
    scope: &str,
) -> Result<DiffSnapshot, EngineError> {
    capture_scoped_diff_with_status(repos, root, base_override, scope, None, None).await
}

struct DiffFiles {
    files: Vec<DiffFileSummary>,
    files_json: String,
    additions: u32,
    deletions: u32,
    truncated: bool,
}

async fn capture_scoped_diff_with_status(
    repos: &Repos,
    root: &Path,
    base_override: Option<&str>,
    scope: &str,
    status: Option<Capture>,
    summary: Option<(&DiffSyncInner, &CheckoutEntry)>,
) -> Result<DiffSnapshot, EngineError> {
    let head = capture_git(root, &["rev-parse", "--verify", "HEAD"], 256)
        .await
        .map(|c| String::from_utf8_lossy(&c.stdout).trim().to_string())
        .unwrap_or_default();
    let base: &str = match base_override {
        Some(base) => base,
        None if head.is_empty() => EMPTY_TREE_SHA,
        None => &head,
    };
    let scope_args: Vec<&str> = match scope {
        "staged" => vec!["--cached", base],
        "unstaged" => vec![],
        _ => vec![base],
    };
    let names_args = [
        vec!["diff", "--name-status", "-z", "--find-renames"],
        scope_args.clone(),
        vec!["--"],
    ]
    .concat();
    let nums_args = [
        vec!["diff", "--numstat", "-z", "--find-renames"],
        scope_args.clone(),
        vec!["--"],
    ]
    .concat();
    let patch_args = [
        vec![
            "diff",
            "--no-ext-diff",
            "--no-color",
            "--find-renames",
            "--unified=3",
        ],
        scope_args,
        vec!["--"],
    ]
    .concat();
    let names = capture_git(root, &names_args, 2 * 1024 * 1024).await?;
    let nums = capture_git(root, &nums_args, 2 * 1024 * 1024).await?;
    // Untracked listing via porcelain status; `--no-optional-locks` keeps this
    // read-only (a status-triggered index refresh would re-kick our own watcher).
    let status = match status {
        Some(status) => status,
        None => {
            capture_git(
                root,
                &[
                    "--no-optional-locks",
                    "status",
                    "--porcelain=v1",
                    "-z",
                    "--untracked-files=all",
                ],
                2 * 1024 * 1024,
            )
            .await?
        }
    };

    let mut files = parse_name_status(&names.stdout);
    apply_numstat(&mut files, &nums.stdout);
    let mut truncated = names.truncated
        || nums.truncated
        || status.truncated
        || has_non_utf8_status_path(&status.stdout);

    // `?? path` records; rename records (`R  new\0old`) consume their extra field.
    let mut untracked: Vec<String> = Vec::new();
    let records = split_z(&status.stdout);
    let mut i = 0usize;
    while i < records.len() {
        let record = &records[i];
        i += 1;
        if record.len() < 3 {
            continue;
        }
        let (code, path) = record.split_at(2);
        if code.starts_with('R') || code.starts_with('C') {
            i += 1; // skip the origin-path field
        }
        if code == "??" && scope != "staged" {
            untracked.push(path.trim_start().to_string());
        }
    }
    untracked.sort();

    // Status now enumerates new directories as individual paths. Keep content
    // work bounded even when thousands of those files are binary or too large
    // to fit in the patch; their Git statuses remain complete independently.
    let mut untracked_budget = MAX_PATCH_BYTES;
    let mut untracked_text = Vec::new();
    for path in untracked {
        if untracked_budget == 0 {
            truncated = true;
            break;
        }
        let full = root.join(&path);
        let binary;
        let mut additions = 0u32;
        let Ok(metadata) = tokio::fs::symlink_metadata(&full).await else {
            continue;
        };
        let size = metadata.len();
        if metadata.is_dir() {
            // Git keeps nested repositories atomic even with
            // `--untracked-files=all`. Surface the directory in the snapshot,
            // but never read through or clean it recursively.
            binary = true;
        } else if size > MAX_PATCH_BYTES as u64 {
            binary = true;
            truncated = true;
        } else {
            let content = if metadata.file_type().is_symlink() {
                // A Git symlink's content is its target path, never the target file.
                tokio::fs::read_link(&full)
                    .await
                    .map(|path| path.to_string_lossy().into_owned().into_bytes())
            } else {
                async {
                    let file = tokio::fs::File::open(&full).await?;
                    let mut bytes = Vec::new();
                    file.take(untracked_budget as u64 + 1)
                        .read_to_end(&mut bytes)
                        .await?;
                    Ok::<_, std::io::Error>(bytes)
                }
                .await
            };
            match content {
                Ok(bytes) => {
                    if bytes.len() > untracked_budget {
                        truncated = true;
                        break;
                    }
                    untracked_budget = untracked_budget.saturating_sub(bytes.len().max(1));
                    binary = bytes.contains(&0);
                    if !binary {
                        let text = String::from_utf8_lossy(&bytes).to_string();
                        additions = if text.is_empty() {
                            0
                        } else {
                            (text.split('\n').count() - usize::from(text.ends_with('\n'))) as u32
                        };
                        untracked_text.push((files.len(), text));
                    }
                }
                Err(_) => continue, // vanished between status and read
            }
        }
        files.push(DiffFileSummary {
            path,
            old_path: None,
            status: "added".to_string(),
            additions,
            deletions: 0,
            binary,
        });
    }

    let capture = DiffFiles {
        additions: files.iter().map(|file| file.additions).sum(),
        deletions: files.iter().map(|file| file.deletions).sum(),
        files_json: serde_json::to_string(&files)
            .map_err(|e| EngineError::Other(format!("diff files serialize: {e}")))?,
        files,
        truncated,
    };
    if let Some((inner, entry)) = summary {
        publish_diff_summary(inner, entry, &capture);
    }
    let branch = repos
        .current_branch(root)
        .await
        .unwrap_or_else(|_| "HEAD".into());
    let tracked = capture_git(root, &patch_args, MAX_PATCH_BYTES).await?;
    let mut patch = String::from_utf8_lossy(&tracked.stdout).into_owned();
    if tracked.truncated {
        let boundary = patch.rfind('\n').unwrap_or(0);
        patch.truncate(boundary);
        patch.push_str("\n# Zuse diff truncated\n");
        truncated = true;
    }
    for (index, text) in untracked_text {
        let addition = untracked_patch(&capture.files[index].path, &text);
        if patch.len() + addition.len() <= MAX_PATCH_BYTES {
            if !patch.is_empty() && !patch.ends_with('\n') {
                patch.push('\n');
            }
            patch.push_str(&addition);
        } else {
            truncated = true;
        }
    }
    let mut hasher = Sha256::new();
    hasher.update(branch.as_bytes());
    hasher.update([0u8]);
    hasher.update(head.as_bytes());
    hasher.update([0u8]);
    hasher.update(patch.as_bytes());
    hasher.update([0u8]);
    hasher.update(capture.files_json.as_bytes());
    hasher.update(if truncated { b"1" } else { b"0" });
    let checksum = crate::repos::hex(&hasher.finalize());

    Ok(DiffSnapshot {
        git_status: Some(git_status::parse(&status.stdout, status.truncated)),
        branch,
        head_sha: (!head.is_empty()).then_some(head),
        patch,
        files: capture.files,
        additions: capture.additions,
        deletions: capture.deletions,
        truncated,
        checksum,
    })
}

fn status_paths(status: &[u8]) -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
    let records: Vec<&[u8]> = status
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty())
        .collect();
    let mut tracked = Vec::new();
    let mut untracked = Vec::new();
    let mut i = 0usize;
    while i < records.len() {
        let record = records[i];
        i += 1;
        if record.len() < 4 || record[2] != b' ' {
            continue;
        }
        let code = &record[..2];
        let path = record[3..].to_vec();
        if code == b"??" {
            untracked.push(path);
            continue;
        }
        if code == b"!!" {
            continue;
        }
        tracked.push(path);
        if (code.contains(&b'R') || code.contains(&b'C')) && i < records.len() {
            tracked.push(records[i].to_vec());
            i += 1;
        }
    }
    tracked.sort();
    tracked.dedup();
    untracked.sort();
    untracked.dedup();
    (tracked, untracked)
}

#[cfg(unix)]
fn path_argument(path: &[u8]) -> OsString {
    use std::os::unix::ffi::OsStringExt as _;
    OsString::from_vec(path.to_vec())
}

#[cfg(not(unix))]
fn path_argument(path: &[u8]) -> OsString {
    OsString::from(String::from_utf8_lossy(path).into_owned())
}

/// Path bytes per git invocation. Windows caps a whole command line at 32,767
/// UTF-16 units (macOS/Linux at 1-2 MiB including the environment); a change
/// set past that must not fail to spawn halfway through a discard.
const MAX_PATH_ARGUMENT_BYTES: usize = 16 * 1024;

/// Split `paths` into consecutive batches of at most `budget` bytes (one NUL
/// per path included). A single path over budget still forms its own batch.
fn path_batches(paths: &[Vec<u8>], budget: usize) -> Vec<&[Vec<u8>]> {
    let mut batches = Vec::new();
    let mut start = 0usize;
    let mut bytes = 0usize;
    for (index, path) in paths.iter().enumerate() {
        let cost = path.len() + 1;
        if index > start && bytes + cost > budget {
            batches.push(&paths[start..index]);
            start = index;
            bytes = 0;
        }
        bytes += cost;
    }
    if start < paths.len() {
        batches.push(&paths[start..]);
    }
    batches
}

async fn run_git_for_paths(
    root: &Path,
    fixed_args: &[OsString],
    paths: &[Vec<u8>],
) -> Result<(), EngineError> {
    for batch in path_batches(paths, MAX_PATH_ARGUMENT_BYTES) {
        run_git_for_path_batch(root, fixed_args, batch).await?;
    }
    Ok(())
}

async fn run_git_for_path_batch(
    root: &Path,
    fixed_args: &[OsString],
    paths: &[Vec<u8>],
) -> Result<(), EngineError> {
    let mut command = tokio::process::Command::new("git");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.as_std_mut().creation_flags(0x08000000);
    }
    command
        .arg("-C")
        .arg(root)
        .arg("--literal-pathspecs")
        .args(fixed_args)
        .arg("--");
    for path in paths {
        command.arg(path_argument(path));
    }
    command.stdin(std::process::Stdio::null());
    let output = command
        .output()
        .await
        .map_err(|error| EngineError::Other(format!("git spawn failed: {error}")))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let message = stderr.trim();
    Err(EngineError::Other(if message.is_empty() {
        format!("git discard failed ({})", output.status)
    } else {
        format!("git: {message}")
    }))
}

/// Restore staged and unstaged tracked paths to the snapshot's HEAD, then ask
/// Git to remove only the exact untracked paths it reported. Ignored files are
/// excluded by porcelain status and `git clean` intentionally omits `-x`;
/// nested repositories and submodule contents are never recursively cleaned.
pub async fn discard_working_tree(
    repos: &Repos,
    root: &Path,
    expected_checksum: &str,
) -> Result<DiffSnapshot, EngineError> {
    let snapshot = capture_diff(repos, root).await?;
    let head = snapshot.head_sha.as_deref().ok_or_else(|| {
        EngineError::Other("cannot discard changes before the first commit".into())
    })?;
    if snapshot.truncated {
        return Err(EngineError::Other(
            "cannot safely discard a partial diff snapshot".into(),
        ));
    }
    if snapshot.checksum != expected_checksum {
        return Err(EngineError::Other(
            "working tree changed since the confirmation was opened".into(),
        ));
    }

    let status = capture_git(
        root,
        &[
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
        ],
        2 * 1024 * 1024,
    )
    .await?;
    if status.truncated {
        return Err(EngineError::Other(
            "cannot safely discard a truncated working-tree status".into(),
        ));
    }
    let (tracked, untracked) = status_paths(&status.stdout);
    let is_directory = |path: &Vec<u8>| {
        std::fs::symlink_metadata(root.join(PathBuf::from(path_argument(path))))
            .is_ok_and(|metadata| metadata.is_dir())
    };
    if untracked.iter().any(is_directory) {
        return Err(EngineError::Other(
            "cannot discard an untracked nested repository safely".into(),
        ));
    }
    // Git tracks files and symlinks, so a tracked path that is a directory on
    // disk is a submodule or a file replaced by a directory. `git restore`
    // leaves submodule contents in place (the final check would then fail
    // after everything else was already discarded) and removes a replacing
    // directory wholesale, ignored files included. Refuse before mutating.
    if tracked.iter().any(is_directory) {
        return Err(EngineError::Other(
            "cannot discard submodule or directory changes safely".into(),
        ));
    }

    let restore_args = [
        OsString::from("restore"),
        OsString::from(format!("--source={head}")),
        OsString::from("--staged"),
        OsString::from("--worktree"),
    ];
    run_git_for_paths(root, &restore_args, &tracked).await?;
    let clean_args = [OsString::from("clean"), OsString::from("-fd")];
    run_git_for_paths(root, &clean_args, &untracked).await?;
    // `--untracked-files=all` gives exact files, so `git clean` can leave
    // their now-empty parent directories behind. Remove only empty ancestors;
    // ignored files or any concurrent writer make `remove_dir` stop safely.
    for path in &untracked {
        let full = root.join(PathBuf::from(path_argument(path)));
        let mut parent = full.parent();
        while let Some(directory) = parent {
            if directory == root || std::fs::remove_dir(directory).is_err() {
                break;
            }
            parent = directory.parent();
        }
    }

    let final_snapshot = capture_diff(repos, root).await?;
    if !final_snapshot.files.is_empty() || !final_snapshot.patch.trim().is_empty() {
        return Err(EngineError::Other(
            "some changes could not be discarded safely".into(),
        ));
    }
    Ok(final_snapshot)
}

/// Snapshot of one COMMIT's changes: first-parent (or the empty tree for a
/// root commit) diffed against the commit itself — the History pane's
/// per-commit tab. Commit-to-commit only: no working tree, no untracked
/// synthesis.
pub async fn capture_commit_diff(
    repos: &Repos,
    root: &Path,
    sha: &str,
) -> Result<DiffSnapshot, EngineError> {
    let base = commit_diff_base(root, sha).await;
    let branch = repos
        .current_branch(root)
        .await
        .unwrap_or_else(|_| "HEAD".into());
    capture_revision_diff(root, &base, sha, &branch).await
}

/// Bounded immutable tree-to-tree review, including reclaimed archive checkouts.
pub(crate) async fn capture_revision_diff(
    root: &Path,
    base: &str,
    sha: &str,
    branch: &str,
) -> Result<DiffSnapshot, EngineError> {
    let names = capture_git(
        root,
        &[
            "diff",
            "--name-status",
            "-z",
            "--find-renames",
            &base,
            sha,
            "--",
        ],
        2 * 1024 * 1024,
    )
    .await?;
    let nums = capture_git(
        root,
        &[
            "diff",
            "--numstat",
            "-z",
            "--find-renames",
            &base,
            sha,
            "--",
        ],
        2 * 1024 * 1024,
    )
    .await?;
    let tracked = capture_git(
        root,
        &[
            "diff",
            "--no-ext-diff",
            "--no-color",
            "--find-renames",
            "--unified=3",
            &base,
            sha,
            "--",
        ],
        MAX_PATCH_BYTES,
    )
    .await?;
    let mut files = parse_name_status(&names.stdout);
    apply_numstat(&mut files, &nums.stdout);
    let mut patch = String::from_utf8_lossy(&tracked.stdout).to_string();
    let truncated = tracked.truncated || names.truncated || nums.truncated;
    if tracked.truncated {
        let boundary = patch.rfind('\n').unwrap_or(0);
        patch.truncate(boundary);
        patch.push_str("\n# Zuse diff truncated\n");
    }
    let additions: u32 = files.iter().map(|f| f.additions).sum();
    let deletions: u32 = files.iter().map(|f| f.deletions).sum();
    let files_json = serde_json::to_string(&files)
        .map_err(|e| EngineError::Other(format!("diff files serialize: {e}")))?;
    let mut hasher = Sha256::new();
    hasher.update(branch.as_bytes());
    hasher.update([0u8]);
    hasher.update(base.as_bytes());
    hasher.update([0u8]);
    hasher.update(sha.as_bytes());
    hasher.update([0u8]);
    hasher.update(patch.as_bytes());
    hasher.update([0u8]);
    hasher.update(files_json.as_bytes());
    hasher.update(if truncated { b"1" } else { b"0" });
    let checksum = crate::repos::hex(&hasher.finalize());
    Ok(DiffSnapshot {
        branch: branch.to_owned(),
        head_sha: Some(sha.to_string()),
        git_status: None,
        patch,
        files,
        additions,
        deletions,
        truncated,
        checksum,
    })
}

/// `git merge-base <base_ref> HEAD` — the diff base for "Branch changes".
/// Errors when the ref is unknown or the histories are unrelated.
pub async fn merge_base(root: &Path, base_ref: &str) -> Result<String, EngineError> {
    let capture = capture_git(root, &["merge-base", base_ref, "HEAD"], 256).await?;
    let sha = String::from_utf8_lossy(&capture.stdout).trim().to_string();
    if sha.is_empty() {
        return Err(EngineError::Other(format!("no merge base with {base_ref}")));
    }
    Ok(sha)
}

/// "Latest turn" capture: tree-to-tree diff from the turn-start snapshot to a
/// fresh [`snapshot_tree`] of the current state. Both trees carry untracked
/// (unignored) files, so no synthesis is needed and a file that was already
/// untracked at turn start diffs correctly (the watch capture's synthesis
/// would misreport it as entirely new).
///
/// The fresh snapshot is layered on the turn's store, so it only writes the
/// files that changed since, and it is deleted again when this returns.
pub async fn capture_turn_diff(
    repos: &Repos,
    root: &Path,
    turn: &TreeSnapshot,
) -> Result<DiffSnapshot, EngineError> {
    let current = turn_snapshot::snapshot_tree_onto(repos, root, Some(turn)).await?;
    let turn_tree = turn.tree();
    let current_tree = current.tree();
    let head = capture_git(root, &["rev-parse", "--verify", "HEAD"], 256)
        .await
        .map(|c| String::from_utf8_lossy(&c.stdout).trim().to_string())
        .unwrap_or_default();
    let branch = repos
        .current_branch(root)
        .await
        .unwrap_or_else(|_| "HEAD".into());

    let names = capture_git_in(
        root,
        &[
            "diff",
            "--name-status",
            "-z",
            "--find-renames",
            turn_tree,
            current_tree,
            "--",
        ],
        2 * 1024 * 1024,
        Some(&current),
    )
    .await?;
    let nums = capture_git_in(
        root,
        &[
            "diff",
            "--numstat",
            "-z",
            "--find-renames",
            turn_tree,
            current_tree,
            "--",
        ],
        2 * 1024 * 1024,
        Some(&current),
    )
    .await?;
    let tracked = capture_git_in(
        root,
        &[
            "diff",
            "--no-ext-diff",
            "--no-color",
            "--find-renames",
            "--unified=3",
            turn_tree,
            current_tree,
            "--",
        ],
        MAX_PATCH_BYTES,
        Some(&current),
    )
    .await?;

    let mut files = parse_name_status(&names.stdout);
    apply_numstat(&mut files, &nums.stdout);
    let mut patch = String::from_utf8_lossy(&tracked.stdout).to_string();
    let truncated = tracked.truncated || names.truncated || nums.truncated;
    if tracked.truncated {
        let boundary = patch.rfind('\n').unwrap_or(0);
        patch.truncate(boundary);
        patch.push_str("\n# Zuse diff truncated\n");
    }

    let additions: u32 = files.iter().map(|f| f.additions).sum();
    let deletions: u32 = files.iter().map(|f| f.deletions).sum();
    let files_json = serde_json::to_string(&files)
        .map_err(|e| EngineError::Other(format!("diff files serialize: {e}")))?;
    let mut hasher = Sha256::new();
    hasher.update(branch.as_bytes());
    hasher.update([0u8]);
    hasher.update(head.as_bytes());
    hasher.update([0u8]);
    hasher.update(patch.as_bytes());
    hasher.update([0u8]);
    hasher.update(files_json.as_bytes());
    hasher.update(if truncated { b"1" } else { b"0" });
    let checksum = crate::repos::hex(&hasher.finalize());

    Ok(DiffSnapshot {
        branch,
        head_sha: (!head.is_empty()).then_some(head),
        git_status: None,
        patch,
        files,
        additions,
        deletions,
        truncated,
        checksum,
    })
}

#[cfg(test)]
mod watch_budget_tests {
    use std::path::Path;

    use notify::{Event, EventKind, event::Flag};

    use super::{has_non_utf8_status_path, is_checkout_change, is_ignored_watch_path};

    #[test]
    fn non_utf8_status_paths_are_marked_unsafe_for_destructive_actions() {
        assert!(has_non_utf8_status_path(b"?? invalid-\xff.txt\0"));
        assert!(!has_non_utf8_status_path(b"?? valid.txt\0"));
    }

    #[test]
    fn watch_path_filter_skips_build_caches_and_git_housekeeping_only() {
        let root = Path::new("/repo");
        for ignored in [
            "/repo/node_modules/pkg/index.js",
            "/repo/target/debug/zuse",
            "/repo/.next/cache/chunk.js",
            "/repo/.DS_Store",
            "/repo/.git/index.lock",
            "/repo/.git/objects/ab/cdef",
            "/repo/.git/logs/HEAD",
            "/repo/.git/worktrees/wt/index.lock",
            "/repo/.git/worktrees/wt/logs/HEAD",
        ] {
            assert!(is_ignored_watch_path(root, Path::new(ignored)), "{ignored}");
        }

        let worktree_git = Path::new("/repo/.git/worktrees/wt");
        for ignored in [
            "/repo/.git/worktrees/wt/objects/12/34",
            "/repo/.git/worktrees/wt/index.lock",
        ] {
            assert!(
                is_ignored_watch_path(worktree_git, Path::new(ignored)),
                "{ignored}"
            );
        }

        for kept in [
            "/repo/src/main.rs",
            "/repo/.git",
            "/repo/.git/HEAD",
            "/repo/.git/index",
            "/repo/.git/refs/heads/main",
            "/repo/.git/packed-refs",
            "/repo/.git/worktrees/wt/HEAD",
        ] {
            assert!(!is_ignored_watch_path(root, Path::new(kept)), "{kept}");
        }

        let nested_root = Path::new("/tmp/target/.cache/repo");
        assert!(!is_ignored_watch_path(
            nested_root,
            Path::new("/tmp/target/.cache/repo/src/lib.rs")
        ));

        let rescan = Event::new(EventKind::Any).set_flag(Flag::Rescan);
        assert!(is_checkout_change(root, &rescan));
    }
}
