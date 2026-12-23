//! Full-text search over the messages of the chats this device hosts.
//!
//! The index follows the snapshot store: whatever saves a chat's snapshot
//! (a running turn, an import, a sync) marks that chat changed, and one
//! background thread reads the snapshot and writes what differs. The index
//! records the snapshot version it read, so the same comparison covers the
//! first run, a crash between the two files, and a rebuilt index.
//!
//! See `internal-docs/chat-search.md`.
mod index;
#[cfg(test)]
mod tests;
mod text;

use index::{Candidate, Index, Reader};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak, mpsc};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use zuse_protocol::Chat;
use zuse_protocol::message_search::{
    MessageAuthor, MessageHit, SearchMessagesRequest, SearchMessagesResult, long_enough,
};
use zuse_protocol::presentation::intern_panel::{intern_chat_id, intern_thread_chat_id};
use zuse_sync::DocsStore;

const LIMIT_DEFAULT: usize = 20;
const LIMIT_MAX: usize = 100;
/// So one long conversation cannot fill the list; find-in-chat has the rest.
const HITS_PER_CHAT: usize = 3;
const DAY_MS: f64 = 24.0 * 60.0 * 60.0 * 1000.0;

/// How hard the background thread may work.
#[derive(Clone, Copy)]
struct Pace {
    /// Wait after start, so opening the app comes first.
    start: Duration,
    /// Shortest time between two reads of the same running chat.
    settle: Duration,
    /// A running chat is read again only after this many times what reading
    /// it cost: a large one is read less often, never more than ~5% of a core.
    chat_rest: u32,
    /// The same between chats while catching up: at most a quarter of a core.
    catch_up_rest: u32,
    /// Shortest time between two comparisons with the chat list.
    compare: Duration,
}

const PACE: Pace = Pace {
    start: Duration::from_secs(3),
    settle: Duration::from_secs(2),
    chat_rest: 20,
    catch_up_rest: 3,
    compare: Duration::from_secs(5),
};

enum Job {
    /// This doc's snapshot was saved or deleted.
    Changed(String),
    /// A search found the file unusable.
    Rebuild,
    Stop,
}

#[derive(Clone)]
pub struct ChatSearch {
    inner: Arc<Inner>,
}

struct Inner {
    jobs: mpsc::Sender<Job>,
    shared: Arc<Shared>,
    chats: watch::Receiver<Vec<Chat>>,
    device_id: String,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        let _ = self.jobs.send(Job::Stop);
    }
}

/// What the searching side reads and the indexing thread sets.
#[derive(Default)]
struct Shared {
    /// `None` until the file is open, and while it is being replaced.
    reader: Mutex<Option<Reader>>,
    caught_up: AtomicBool,
    /// Nothing is being indexed: the file cannot be opened or written.
    /// Asking again soon would find nothing new.
    stalled: AtomicBool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Chats a person sees in lists here. Another device's chats are that
/// device's to index; workers and Intern conversations are not in the
/// palette's threads either.
fn indexed(chat: &Chat, device_id: &str) -> bool {
    chat.device_id == device_id
        && chat.is_top_level()
        && !intern_chat_id(&chat.id)
        && !intern_thread_chat_id(&chat.id)
}

impl ChatSearch {
    pub(crate) fn start(
        store: &Arc<DocsStore>,
        root: &Path,
        chats: watch::Receiver<Vec<Chat>>,
        device_id: &str,
    ) -> Self {
        Self::start_at(store, root, chats, device_id, PACE)
    }

    fn start_at(
        store: &Arc<DocsStore>,
        root: &Path,
        chats: watch::Receiver<Vec<Chat>>,
        device_id: &str,
        pace: Pace,
    ) -> Self {
        let (jobs, inbox) = mpsc::channel();
        let shared = Arc::new(Shared::default());
        let changed = jobs.clone();
        store.on_snapshot_change(move |doc| {
            let _ = changed.send(Job::Changed(doc.to_owned()));
        });
        let worker = Worker {
            store: Arc::downgrade(store),
            root: root.to_owned(),
            chats: chats.clone(),
            device_id: device_id.to_owned(),
            shared: shared.clone(),
            pace,
            due: HashMap::new(),
            next_read: HashMap::new(),
            behind: VecDeque::new(),
            compare_at: None,
        };
        let flags = shared.clone();
        let thread = std::thread::Builder::new()
            .name("chat-search".into())
            .spawn(move || worker.run(inbox))
            .inspect_err(|error| {
                flags.stalled.store(true, Ordering::Release);
                tracing::warn!(%error, "chat search not started");
            })
            .ok();
        Self {
            inner: Arc::new(Inner {
                jobs,
                shared,
                chats,
                device_id: device_id.to_owned(),
                thread: Mutex::new(thread),
            }),
        }
    }

    /// Stop indexing and close the file. The next start picks up the rest.
    pub(crate) fn shutdown(&self) {
        let _ = self.inner.jobs.send(Job::Stop);
        if let Some(thread) = lock(&self.inner.thread).take() {
            let _ = thread.join();
        }
        lock(&self.inner.shared.reader).take();
    }

    /// Blocking. `shown` drops chats the caller's lists leave out.
    pub(crate) fn search(
        &self,
        request: &SearchMessagesRequest,
        shown: impl Fn(&Chat) -> bool,
    ) -> SearchMessagesResult {
        let shared = &self.inner.shared;
        let mut result = SearchMessagesResult {
            hits: Vec::new(),
            indexing: !shared.caught_up.load(Ordering::Acquire)
                && !shared.stalled.load(Ordering::Acquire),
        };
        if !long_enough(&request.query) {
            return result;
        }
        let Some(query) = text::Query::parse(&request.query) else {
            return result;
        };
        let chats: HashMap<String, bool> = self
            .inner
            .chats
            .borrow()
            .iter()
            .filter(|chat| indexed(chat, &self.inner.device_id) && shown(chat))
            .map(|chat| (chat.id.clone(), chat.archived))
            .collect();
        let limit = request
            .limit
            .map_or(LIMIT_DEFAULT, usize::from)
            .clamp(1, LIMIT_MAX);
        let mut reader = lock(&shared.reader);
        let Some(open) = reader.as_ref() else {
            return result;
        };
        let found = open.search(&query.expression()).and_then(|(found, texts)| {
            rank(found, &chats, chrono::Utc::now().timestamp_millis(), limit)
                .into_iter()
                .map(|hit| {
                    let text::Snippet { text, ranges, find } =
                        text::snippet(&texts.get(&hit)?, &query);
                    Ok(MessageHit {
                        archived: chats.get(&hit.chat).copied().unwrap_or(false),
                        chat_id: hit.chat,
                        message_id: hit.message,
                        part_id: hit.part,
                        author: hit.author,
                        at: chrono::DateTime::from_timestamp_millis(hit.at).unwrap_or_default(),
                        snippet: text,
                        ranges,
                        find,
                    })
                })
                .collect()
        });
        match found {
            Ok(hits) => result.hits = hits,
            Err(error) if index::damaged(&error) => {
                tracing::warn!(%error, "chat search index damaged; rebuilding");
                shared.caught_up.store(false, Ordering::Release);
                reader.take();
                let _ = self.inner.jobs.send(Job::Rebuild);
                result.indexing = true;
            }
            Err(error) => tracing::warn!(%error, "chat search failed"),
        }
        result
    }
}

/// Order text matches the way people look for them: what they wrote
/// themselves first, recent before old, archived last. A message counts once
/// and a chat at most [`HITS_PER_CHAT`] times.
fn rank(
    mut found: Vec<Candidate>,
    chats: &HashMap<String, bool>,
    now: i64,
    limit: usize,
) -> Vec<Candidate> {
    found.retain_mut(|hit| {
        let Some(archived) = chats.get(&hit.chat) else {
            return false;
        };
        if hit.author == MessageAuthor::User {
            hit.score *= 1.2;
        }
        // Halved for something old, most of that within the first months.
        let days = (now.saturating_sub(hit.at)).max(0) as f64 / DAY_MS;
        hit.score *= 0.5 + 0.5 / (1.0 + days / 60.0);
        if *archived {
            hit.score *= 0.5;
        }
        true
    });
    found.sort_by(|a, b| b.score.total_cmp(&a.score).then(b.at.cmp(&a.at)));
    let mut messages = HashSet::new();
    let mut per_chat: HashMap<String, usize> = HashMap::new();
    found.retain(|hit| {
        if !messages.insert((hit.chat.clone(), hit.message.clone())) {
            return false;
        }
        let count = per_chat.entry(hit.chat.clone()).or_default();
        *count += 1;
        *count <= HITS_PER_CHAT
    });
    found.truncate(limit);
    found
}

struct Worker {
    /// Weak: the store's listener holds our channel, and a retired store
    /// must be able to close.
    store: Weak<DocsStore>,
    root: PathBuf,
    chats: watch::Receiver<Vec<Chat>>,
    device_id: String,
    shared: Arc<Shared>,
    pace: Pace,
    /// Changed chats, and when each may be read.
    due: HashMap<String, Instant>,
    /// Earliest next read of a chat that was read recently.
    next_read: HashMap<String, Instant>,
    /// Chats found out of date by a comparison, most recent first.
    behind: VecDeque<String>,
    compare_at: Option<Instant>,
}

impl Worker {
    fn run(mut self, inbox: mpsc::Receiver<Job>) {
        // Changes queue up in the channel meanwhile. Stopping still works.
        let mut early = Vec::new();
        let start = Instant::now() + self.pace.start;
        loop {
            match inbox.recv_timeout(start.saturating_duration_since(Instant::now())) {
                Ok(Job::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => return,
                Ok(job) => early.push(job),
                Err(mpsc::RecvTimeoutError::Timeout) => break,
            }
        }
        let mut index = match Index::open(&self.root) {
            Ok(index) => index,
            Err(error) => {
                tracing::warn!(%error, "chat search unavailable");
                self.shared.stalled.store(true, Ordering::Release);
                return;
            }
        };
        self.open_reader();
        self.compare_at = Some(Instant::now());
        // The first comparison covers every early change.
        drop(early);

        let mut rest_until = Instant::now();
        loop {
            let now = Instant::now();
            let next = self
                .due
                .values()
                .copied()
                .chain(self.compare_at)
                .chain((!self.behind.is_empty()).then_some(rest_until))
                .min();
            let job = match next {
                Some(at) => inbox.recv_timeout(at.saturating_duration_since(now)),
                None => inbox
                    .recv()
                    .map_err(|_| mpsc::RecvTimeoutError::Disconnected),
            };
            let worked = match job {
                Ok(Job::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => return,
                Ok(Job::Changed(doc)) => {
                    self.changed(doc);
                    continue;
                }
                Ok(Job::Rebuild) => Err(None),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if self.store.strong_count() == 0 {
                        return;
                    }
                    let started = Instant::now();
                    let worked = self.work(&mut index, started >= rest_until);
                    if let Ok(true) = worked {
                        rest_until = Instant::now() + started.elapsed() * self.pace.catch_up_rest;
                    }
                    worked.map_err(Some)
                }
            };
            let Err(error) = worked else { continue };
            match error {
                Some(error) if !index::damaged(&error) => {
                    // Disk full, or a lock held too long. Chats that were
                    // not written stay out of date and are found again.
                    tracing::warn!(%error, "chat search index not updated");
                    self.shared.stalled.store(true, Ordering::Release);
                    self.compare_soon(Duration::from_secs(60));
                    continue;
                }
                _ => {}
            }
            lock(&self.shared.reader).take();
            self.shared.caught_up.store(false, Ordering::Release);
            // Close the damaged file before it is deleted.
            drop(index);
            index = match Index::create(&self.root) {
                Ok(index) => index,
                Err(error) => {
                    tracing::warn!(%error, "chat search unavailable");
                    self.shared.stalled.store(true, Ordering::Release);
                    return;
                }
            };
            self.open_reader();
            self.behind.clear();
            self.compare_at = Some(Instant::now());
        }
    }

    fn open_reader(&self) {
        match Reader::open(&self.root) {
            Ok(reader) => *lock(&self.shared.reader) = Some(reader),
            Err(error) => tracing::warn!(%error, "chat search index not readable"),
        }
    }

    fn changed(&mut self, doc: String) {
        // Chat rows and anything else that is not a chat: the list may have
        // gained, lost or moved one.
        if !self.chats.borrow().iter().any(|chat| chat.id == doc) {
            self.compare_soon(self.pace.compare);
        }
        let now = Instant::now();
        let at = self.next_read.get(&doc).copied().unwrap_or(now).max(now);
        self.due.entry(doc).or_insert(at);
    }

    fn compare_soon(&mut self, after: Duration) {
        self.compare_at
            .get_or_insert_with(|| Instant::now() + after);
    }

    /// Do what is due. `Ok(true)` after reading a chat that was behind.
    fn work(&mut self, index: &mut Index, catch_up: bool) -> index::Result<bool> {
        let Some(store) = self.store.upgrade() else {
            return Ok(false);
        };
        let now = Instant::now();
        self.next_read.retain(|_, at| *at > now);
        let due: Vec<String> = self
            .due
            .iter()
            .filter(|(_, at)| **at <= now)
            .map(|(chat, _)| chat.clone())
            .collect();
        for chat in due {
            self.due.remove(&chat);
            self.behind.retain(|behind| behind != &chat);
            self.read(index, &store, &chat)?;
        }
        if self.compare_at.is_some_and(|at| at <= now) {
            self.compare_at = None;
            self.compare(index, &store)?;
        }
        let mut worked = false;
        if catch_up && let Some(chat) = self.behind.pop_front() {
            self.read(index, &store, &chat)?;
            worked = true;
        }
        if self.behind.is_empty()
            && self.compare_at.is_none()
            && !self.shared.caught_up.swap(true, Ordering::AcqRel)
        {
            tracing::info!("chat search index is up to date");
        }
        Ok(worked)
    }

    /// Find chats whose snapshot moved on without us, and entries of chats
    /// that are gone. Reads ids and counters, no messages.
    fn compare(&mut self, index: &mut Index, store: &DocsStore) -> index::Result<()> {
        let mut known = index.chats()?;
        let versions: HashMap<String, i64> = match store.snapshot_versions() {
            Ok(versions) => versions.into_iter().collect(),
            Err(error) => {
                tracing::warn!(%error, "chat search could not list chats");
                self.shared.stalled.store(true, Ordering::Release);
                self.compare_soon(Duration::from_secs(60));
                return Ok(());
            }
        };
        let mut behind: Vec<_> = self
            .chats
            .borrow()
            .iter()
            .filter(|chat| indexed(chat, &self.device_id))
            .filter_map(|chat| {
                let version = versions.get(&chat.id)?;
                (known.remove(&chat.id) != Some(*version)).then(|| {
                    let at = chat.last_message_at.unwrap_or(chat.created_at);
                    (std::cmp::Reverse(at), chat.id.clone())
                })
            })
            .collect();
        behind.sort();
        self.behind = behind
            .into_iter()
            .map(|(_, chat)| chat)
            .filter(|chat| !self.due.contains_key(chat))
            .collect();
        for gone in known.into_keys() {
            index.remove(&gone)?;
        }
        self.shared.stalled.store(false, Ordering::Release);
        Ok(())
    }

    fn read(&mut self, index: &mut Index, store: &DocsStore, chat: &str) -> index::Result<()> {
        let wanted = self
            .chats
            .borrow()
            .iter()
            .any(|row| row.id == chat && indexed(row, &self.device_id));
        if !wanted {
            return index.remove(chat);
        }
        let started = Instant::now();
        let (bytes, version) = match store.load_versioned_snapshot(chat) {
            Ok(Some(snapshot)) => snapshot,
            Ok(None) => return index.remove(chat),
            Err(error) => {
                tracing::warn!(%chat, %error, "chat search could not read a chat");
                return Ok(());
            }
        };
        let raw = loro::LoroDoc::new();
        let entries = raw
            .import(&bytes)
            .map_err(|error| error.to_string())
            .and_then(|_| {
                zuse_doc::SessionDoc::from_doc(raw)
                    .read_entries()
                    .map_err(|error| error.to_string())
            })
            .unwrap_or_else(|error| {
                // Recorded as read, or every start would try it again.
                tracing::warn!(%chat, %error, "chat search skipped an unreadable chat");
                Vec::new()
            });
        drop(bytes);
        // Hits name entries the way transcripts show them: a reply that
        // continues an earlier one is part of it.
        index.update(chat, version, &zuse_doc::join_continuation_entries(entries))?;
        let rest = (started.elapsed() * self.pace.chat_rest).max(self.pace.settle);
        self.next_read
            .insert(chat.to_owned(), Instant::now() + rest);
        Ok(())
    }
}
