//! The outbox: how a message leaves this device for a cloud conversation.
//!
//! ```text
//! send ─▶ row saved (text, settings, copies of its files) ─▶ one lane per conversation, in order
//!           ─▶ files uploaded ─▶ request frozen ─▶ the same bytes, again and again, until an answer
//!                ├─ receipt ───────────▶ row gone: the server's record is the message
//!                ├─ receipt cancelled ─▶ row `cancelled` ┐ kept, with its files, until a composer
//!                └─ refusal ───────────▶ row `refused`   ┘ saved the draft and said so (`ack`)
//! cancel ─▶ nothing left this device yet: `cancelled` at once
//!        └▶ else the server is asked until it answers: `cancelled`, or the record stands
//!             (and a Stop stops its turn there)
//! prepare ─▶ a draft's file uploads now, under its own name ─▶ a row that names it takes
//!            the upload along (waits for it; uploads it itself if that failed)
//!         └▶ nobody sent it and the app let go: stopped
//! ```
//!
//! What holds:
//! - The row is saved before anything else happens, so quitting at any point
//!   ends with exactly one of: the server's record, or the row.
//! - Nothing but a receipt saying `cancelled` or a refusal ends a row as a
//!   draft. No timeout does.
//! - A conversation's next message is not sent before this one has an answer.
//! - Lanes run for every conversation with a row, whichever computer the app
//!   shows. A lane whose account or workspace is not the open one waits.
//!
//! [`Server`] is the seam to the network; nothing above it knows HTTP.
use async_trait::async_trait;
use futures::{StreamExt, stream::BoxStream};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use tokio::{
    sync::{Notify, watch},
    time::Duration,
};
use tokio_util::task::AbortOnDropHandle;
use zuse_protocol::{
    message_budget as budget,
    messages::{
        Act, Answer, MessageRecord, MessageState, Paused, RECENT_FINISHED, ReadQuery, Records,
        Refusal, RefusalReason, SettingsView, Verb,
    },
    methods::outbox::{
        Ack, Conversation, LocalFile, Prepare, Prepared, Row, RowState, Send, Watch, Watched,
        unsaved,
    },
};
use zuse_sync::DocsStore;

pub(crate) use crate::cloud::messages::{Placed, UploadFailed};

pub(crate) mod cloud;
#[cfg(test)]
mod sender_suite;
#[cfg(test)]
mod tests;

/// The seam between the outbox and the server. Every call is one request.
#[async_trait]
pub(crate) trait Server: std::marker::Send + Sync {
    /// Post a frozen submit.
    async fn submit(&self, to: &Conversation, body: &str) -> Answer;
    /// Post a frozen act on `message`.
    async fn act(&self, to: &Conversation, message: &str, body: &str) -> Answer;
    /// Stop the turn of `message`, which the server has. `false`: no answer,
    /// so ask again.
    async fn stop(&self, to: &Conversation, message: &str) -> bool;
    /// `None`: no answer, so ask again. A refusal is final.
    async fn read(&self, to: &Conversation, query: &ReadQuery) -> Option<Result<Records, Refusal>>;
    /// Put a file where the conversation's computer can read it. `upload`
    /// names this file of its message, the same on every attempt. `sent`
    /// is set to the bytes that are up as they go.
    async fn upload(
        &self,
        to: &Conversation,
        message: &str,
        upload: &str,
        file: &LocalFile,
        sent: &AtomicU64,
    ) -> Result<Placed, UploadFailed>;
    /// Whether `to` can be sent to now: the app is signed in as its account
    /// and organization. While it is not, nothing is asked and the row says
    /// so.
    fn open(&self, _to: &Conversation) -> bool {
        true
    }
    /// One item each time something on `to`'s computer may have changed.
    fn changes(&self, _to: &Conversation) -> BoxStream<'static, ()> {
        futures::stream::pending().boxed()
    }
}

/// How often a row says how much of its files is up.
const PROGRESS_EVERY: Duration = Duration::from_millis(200);
/// How often a file uploading ahead of its message is tried.
const AHEAD_TRIES: u32 = 3;

/// A draft's file uploading ahead of its message, by its upload id.
struct Ahead {
    to: Conversation,
    sent: Arc<AtomicU64>,
    total: u64,
    /// `None` while it goes; then where it is, or `Err`: the send uploads it.
    placed: watch::Receiver<Option<Result<Placed, ()>>>,
    /// A row names it: the app letting go no longer stops it.
    claimed: Arc<AtomicBool>,
    _upload: AbortOnDropHandle<()>,
}
type Aheads = Arc<Mutex<HashMap<String, Ahead>>>;
fn aheads(aheads: &Aheads) -> MutexGuard<'_, HashMap<String, Ahead>> {
    aheads.lock().unwrap_or_else(|e| e.into_inner())
}
/// Stops an upload nobody sent when the app lets go of it.
struct LetGo {
    aheads: Aheads,
    id: String,
    claimed: Arc<AtomicBool>,
}
impl Drop for LetGo {
    fn drop(&mut self) {
        if !self.claimed.load(Ordering::SeqCst) {
            aheads(&self.aheads).remove(&self.id);
        }
    }
}

/// How long an attempt may take and how long to wait before the next.
#[derive(Clone, Debug)]
pub(crate) struct Timing {
    pub(crate) attempt: Duration,
    /// The wait before each resend; the last one repeats.
    pub(crate) backoff: Vec<Duration>,
    /// The wait while the system says there is no connection: it may be wrong.
    pub(crate) offline: Duration,
}
impl Default for Timing {
    fn default() -> Self {
        Self {
            attempt: budget::ATTEMPT,
            backoff: (1..=5).map(budget::backoff).collect(),
            offline: Duration::from_secs(15),
        }
    }
}
impl Timing {
    fn wait(&self, retry: u32) -> Duration {
        let last = self.backoff.len().saturating_sub(1);
        let at = (retry.saturating_sub(1) as usize).min(last);
        self.backoff.get(at).copied().unwrap_or(Duration::ZERO)
    }
}

/// A row as it is saved.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    row: Row,
    /// Where each uploaded file is, in the order of `row.files`.
    #[serde(default)]
    placed: Vec<Placed>,
    /// The request, frozen once every file is placed. Never changed after.
    #[serde(default)]
    body: Option<String>,
    /// A request for it may have left this device: only the server knows now
    /// whether it has the message.
    #[serde(default)]
    attempted: bool,
    /// The person removed it: once the server confirms the cancel the row
    /// goes, and its text returns to no draft.
    #[serde(default)]
    discard: bool,
}
impl Saved {
    fn id(&self) -> &str {
        &self.row.submit.message_id
    }
}

/// What one conversation's watchers see.
#[derive(Clone, Default)]
struct Held {
    rows: Vec<Saved>,
    records: Vec<MessageRecord>,
    settings: Option<SettingsView>,
    /// What the newest read said of the queue: paused or not.
    paused: Option<Paused>,
    /// The newest read was refused.
    refusal: Option<Refusal>,
    /// The revision the records were read up to.
    revision: Option<i64>,
}
impl Held {
    fn watched(&self) -> Watched {
        Watched {
            sending: self.rows.iter().map(|saved| saved.row.clone()).collect(),
            records: self.records.clone(),
            settings: self.settings.clone(),
            paused: self.paused.clone(),
            refusal: self.refusal.clone(),
        }
    }
    fn take(&mut self, read: Records) {
        self.paused = read.paused;
        self.refusal = None;
        for record in read.records {
            match self
                .records
                .iter_mut()
                .find(|known| known.message_id == record.message_id)
            {
                Some(known) => *known = record,
                None => self.records.push(record),
            }
        }
        self.records.sort_by_key(|record| record.accepted_at);
        // Like a first read: the newest settled ones and every other.
        let mut extra = self
            .records
            .iter()
            .filter(|record| record.settled())
            .count()
            .saturating_sub(RECENT_FINISHED);
        self.records.retain(|record| {
            let drop = extra > 0 && record.settled();
            extra -= usize::from(drop);
            !drop
        });
        if self
            .settings
            .as_ref()
            .is_none_or(|known| known.revision <= read.settings.revision)
        {
            self.settings = Some(read.settings);
        }
        self.revision = Some(read.revision);
    }
}

struct Lane {
    held: Arc<watch::Sender<Held>>,
    /// Asks the reader for the records.
    read: Arc<Notify>,
    _worker: AbortOnDropHandle<()>,
    _reader: AbortOnDropHandle<()>,
}

/// Where rows and their files are kept. `None` keeps them in memory only.
#[derive(Clone, Default)]
pub(crate) struct Disk {
    pub(crate) store: Option<Arc<DocsStore>>,
    /// A folder per message for the copies of its files.
    pub(crate) files: Option<PathBuf>,
}
impl Disk {
    fn save(&self, saved: &Saved) -> anyhow::Result<()> {
        if let Some(store) = &self.store {
            store.save_outgoing(saved.id(), &serde_json::to_string(saved)?)?;
        }
        Ok(())
    }
    fn remove(&self, id: &str) {
        if let Some(store) = &self.store
            && let Err(error) = store.remove_outgoing(id)
        {
            // Sent again after a restart, under the same id.
            tracing::error!(message = %id, %error, "a sent message could not be removed from the outbox");
        }
        if let Some(folder) = self.folder(id) {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
    fn folder(&self, id: &str) -> Option<PathBuf> {
        Some(self.files.as_ref()?.join(digest(id)))
    }
    /// Copy `files` into the message's folder. The copies are the row's.
    fn keep(&self, id: &str, files: &[LocalFile]) -> std::io::Result<Vec<LocalFile>> {
        let Some(folder) = self.folder(id).filter(|_| !files.is_empty()) else {
            return Ok(files.to_vec());
        };
        std::fs::create_dir_all(&folder)?;
        files
            .iter()
            .enumerate()
            .map(|(index, file)| {
                let name = Path::new(&file.name)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("file");
                let to = folder.join(format!("{index}-{name}"));
                if Path::new(&file.path) != to {
                    std::fs::copy(&file.path, &to)?;
                }
                Ok(LocalFile {
                    path: to.to_string_lossy().into_owned(),
                    ..file.clone()
                })
            })
            .collect()
    }
}
fn size(file: &LocalFile) -> u64 {
    std::fs::metadata(&file.path).map_or(0, |file| file.len())
}
fn digest(text: &str) -> String {
    use sha2::{Digest as _, Sha256};
    let hash = Sha256::digest(text.as_bytes());
    hash.iter().take(20).map(|b| format!("{b:02x}")).collect()
}

struct Inner {
    server: Arc<dyn Server>,
    disk: Disk,
    timing: Timing,
    lanes: Mutex<HashMap<Conversation, Lane>>,
    aheads: Aheads,
}
#[derive(Clone)]
pub(crate) struct Submit(Arc<Inner>);

/// The engine's one [`Submit`], made when it is first served.
#[derive(Clone)]
pub(crate) struct Shared {
    disk: Disk,
    submit: Arc<std::sync::OnceLock<Submit>>,
}
impl Shared {
    pub(crate) fn new(store: Arc<DocsStore>, files: PathBuf) -> Self {
        Self {
            disk: Disk {
                store: Some(store),
                files: Some(files),
            },
            submit: Arc::default(),
        }
    }
    #[cfg(test)]
    pub(crate) fn started(&self) -> bool {
        self.submit.get().is_some()
    }
    pub(crate) fn get(&self, auth: crate::cloud::identity::CloudIdentity) -> &Submit {
        self.submit.get_or_init(|| {
            let api = crate::cloud::CloudApi::shared()
                .inspect_err(|error| tracing::warn!(%error, "messages can't reach the cloud"))
                .ok();
            Submit::new(
                Arc::new(cloud::Cloud::new(api, auth)),
                self.disk.clone(),
                Timing::default(),
            )
        })
    }
}

impl Submit {
    /// Take up what an earlier run left. Must be called inside a Tokio
    /// runtime.
    pub(crate) fn new(server: Arc<dyn Server>, disk: Disk, timing: Timing) -> Self {
        let submit = Self(Arc::new(Inner {
            server,
            disk,
            timing,
            lanes: Mutex::default(),
            aheads: Aheads::default(),
        }));
        let saved = submit
            .0
            .disk
            .store
            .as_ref()
            .map(|store| store.outgoing())
            .transpose()
            .unwrap_or_else(|error| {
                tracing::error!(%error, "the outbox could not be read");
                None
            });
        for body in saved.unwrap_or_default() {
            match serde_json::from_str::<Saved>(&body) {
                Ok(saved) => submit.list(saved),
                Err(error) => tracing::error!(%error, "an outbox row could not be read"),
            }
        }
        submit
    }

    /// Serve `OutboxSend`, `OutboxWatch` and `OutboxAck`.
    pub(crate) async fn handle(
        &self,
        method: &str,
        params: Value,
    ) -> Result<zuse_rpc::RpcReply, zuse_rpc::RpcError> {
        use zuse_protocol::methods;
        use zuse_rpc::{RpcError, RpcReply};
        let bad = |error: serde_json::Error| RpcError::BadParams(error.to_string());
        match method {
            methods::OUTBOX_SEND => {
                let send = serde_json::from_value(params).map_err(bad)?;
                RpcReply::value(&self.send(send).await.map_err(RpcError::Failed)?)
            }
            methods::OUTBOX_ACK => {
                let ack: Ack = serde_json::from_value(params).map_err(bad)?;
                RpcReply::value(&serde_json::json!({ "removed": self.ack(&ack) }))
            }
            methods::OUTBOX_PREPARE => {
                let prepare: Prepare = serde_json::from_value(params).map_err(bad)?;
                Ok(RpcReply::Stream(
                    self.prepare(prepare)
                        .map(|prepared| serde_json::json!(prepared))
                        .boxed(),
                ))
            }
            methods::OUTBOX_WATCH => {
                let watch: Watch = serde_json::from_value(params).map_err(bad)?;
                Ok(RpcReply::Stream(
                    self.watch(&watch.conversation)
                        .map(|watched| serde_json::json!(watched))
                        .boxed(),
                ))
            }
            _ => Err(RpcError::UnknownMethod(method.into())),
        }
    }

    fn lanes(&self) -> MutexGuard<'_, HashMap<Conversation, Lane>> {
        self.0.lanes.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn lane<R>(&self, to: &Conversation, use_lane: impl FnOnce(&Lane) -> R) -> R {
        let mut lanes = self.lanes();
        let lane = lanes.entry(to.clone()).or_insert_with(|| {
            let held = Arc::new(watch::Sender::new(Held::default()));
            let read = Arc::new(Notify::new());
            let worker = Worker {
                to: to.clone(),
                server: self.0.server.clone(),
                disk: self.0.disk.clone(),
                timing: self.0.timing.clone(),
                held: held.clone(),
                read: read.clone(),
                aheads: self.0.aheads.clone(),
                current: String::new(),
                retries: 0,
            };
            let reader = Reader {
                to: to.clone(),
                server: self.0.server.clone(),
                timing: self.0.timing.clone(),
                held: held.clone(),
                read: read.clone(),
            };
            Lane {
                held,
                read,
                _worker: AbortOnDropHandle::new(tokio::spawn(worker.run())),
                _reader: AbortOnDropHandle::new(tokio::spawn(reader.run())),
            }
        });
        use_lane(lane)
    }
    fn list(&self, saved: Saved) {
        self.lane(&saved.row.conversation.clone(), |lane| {
            lane.held.send_modify(|held| {
                if !held.rows.iter().any(|known| known.id() == saved.id()) {
                    held.rows.push(saved);
                }
            });
        });
    }
    fn row(&self, to: &Conversation, id: &str) -> Option<Row> {
        self.lane(to, |lane| {
            let held = lane.held.borrow();
            let saved = held.rows.iter().find(|saved| saved.id() == id);
            saved.map(|saved| saved.row.clone())
        })
    }

    /// Save the message on this device and return. Sending goes on by itself.
    /// An id this outbox holds returns that row and changes nothing.
    pub(crate) async fn send(&self, send: Send) -> Result<Row, String> {
        let id = send.submit.message_id.clone();
        if id.is_empty() || id.len() > 128 {
            return Err("This message has no identity. Send it again.".into());
        }
        let content = &send.submit.content;
        if content.text.trim().is_empty() && send.files.is_empty() && content.attachments.is_empty()
        {
            return Err("Write a message first.".into());
        }
        if let Some(row) = self.row(&send.conversation, &id) {
            return Ok(row);
        }
        let disk = self.0.disk.clone();
        let (kept_id, files) = (id.clone(), send.files);
        let files = tokio::task::spawn_blocking(move || disk.keep(&kept_id, &files))
            .await
            .map_err(std::io::Error::other)
            .and_then(|kept| kept)
            .map_err(|error| {
                tracing::error!(message = %id, %error, "a message's files could not be saved before sending");
                unsaved(&error)
            })?;
        // Uploads started for its files are the message's from here on.
        for upload in files.iter().filter_map(|file| file.upload_id.as_ref()) {
            if let Some(ahead) = aheads(&self.0.aheads).get(upload) {
                ahead.claimed.store(true, Ordering::SeqCst);
            }
        }
        let upload_total = files.iter().map(size).sum();
        let saved = Saved {
            row: Row {
                conversation: send.conversation,
                submit: send.submit,
                files,
                created_at: chrono::Utc::now().timestamp_millis(),
                cancelling: false,
                uploaded: 0,
                upload_total,
                waiting_for: None,
                state: RowState::Sending,
            },
            placed: Vec::new(),
            body: None,
            attempted: false,
            discard: false,
        };
        // The same id may have been saved meanwhile: that row stands.
        if let Some(row) = self.row(&saved.row.conversation, &id) {
            return Ok(row);
        }
        self.0.disk.save(&saved).map_err(|error| {
            tracing::error!(message = %id, %error, "a message could not be saved before sending");
            unsaved(error.as_ref())
        })?;
        let row = saved.row.clone();
        self.list(saved);
        Ok(row)
    }

    /// The person pressed Stop for message `id`, or with `discard` removed
    /// it. `false`: this outbox does not hold it, so the server has it and is
    /// to be told. `true`: the row says what becomes of it: `cancelled`, for a
    /// draft to take its text back, or removed, gone for good.
    pub(crate) fn cancel(&self, to: &Conversation, id: &str, discard: bool) -> bool {
        self.lane(to, |lane| {
            let mut found = false;
            lane.held.send_if_modified(|held| {
                let Some(saved) = held.rows.iter_mut().find(|saved| saved.id() == id) else {
                    return false;
                };
                found = true;
                if saved.row.state != RowState::Sending || saved.row.cancelling {
                    return false;
                }
                saved.row.cancelling = true;
                saved.discard = discard;
                if let Err(error) = self.0.disk.save(saved) {
                    tracing::error!(message = %id, %error, "a cancel could not be saved");
                }
                true
            });
            found
        })
    }

    /// The text and files of a refused or cancelled row are in a draft: the
    /// row goes. `false` when there was nothing to drop.
    pub(crate) fn ack(&self, ack: &Ack) -> bool {
        self.lane(&ack.conversation, |lane| {
            lane.held.send_if_modified(|held| {
                let before = held.rows.len();
                held.rows.retain(|saved| {
                    saved.id() != ack.message_id || saved.row.state == RowState::Sending
                });
                if held.rows.len() == before {
                    return false;
                }
                self.0.disk.remove(&ack.message_id);
                true
            })
        })
    }

    /// Upload a draft's file now, ahead of its message: how far it is, until
    /// the stream is dropped. Dropping it before a send named the upload
    /// stops it.
    pub(crate) fn prepare(&self, prepare: Prepare) -> BoxStream<'static, Prepared> {
        let Prepare {
            conversation: to,
            upload_id: id,
            file,
        } = prepare;
        let (sent, total, placed, claimed) = {
            let mut aheads = aheads(&self.0.aheads);
            let ahead = aheads.entry(id.clone()).or_insert_with(|| {
                let sent = Arc::new(AtomicU64::new(0));
                let (done, placed) = watch::channel(None);
                let (server, timing) = (self.0.server.clone(), self.0.timing.clone());
                let (lane, id, file, up) = (to.clone(), id.clone(), file.clone(), sent.clone());
                let total = size(&file);
                let upload = async move {
                    let mut tries = 0;
                    let placed = loop {
                        tries += 1;
                        match server.upload(&lane, &id, &id, &file, &up).await {
                            Ok(placed) => break Ok(placed),
                            Err(UploadFailed::NoAnswer(_)) if tries < AHEAD_TRIES => {
                                tokio::time::sleep(timing.wait(tries)).await;
                            }
                            Err(_) => break Err(()),
                        }
                    };
                    let _ = done.send(Some(placed));
                };
                Ahead {
                    to: to.clone(),
                    sent,
                    total,
                    placed,
                    claimed: Arc::default(),
                    _upload: AbortOnDropHandle::new(tokio::spawn(upload)),
                }
            });
            (
                ahead.sent.clone(),
                ahead.total,
                ahead.placed.clone(),
                ahead.claimed.clone(),
            )
        };
        let let_go = LetGo {
            aheads: self.0.aheads.clone(),
            id,
            claimed,
        };
        futures::stream::unfold(
            (let_go, placed, false),
            move |(let_go, mut placed, ended)| {
                let sent = sent.clone();
                async move {
                    if ended {
                        // Held open: the app lets go by dropping it.
                        return std::future::pending().await;
                    }
                    let ended = tokio::time::timeout(PROGRESS_EVERY, async {
                        placed.wait_for(Option::is_some).await.is_ok()
                    });
                    let done = ended.await.unwrap_or(false);
                    let up = match (done, &*placed.borrow()) {
                        (true, Some(Ok(_))) => total,
                        _ => sent.load(Ordering::Relaxed).min(total),
                    };
                    let now = Prepared {
                        sent: up,
                        total,
                        done,
                    };
                    Some((now, (let_go, placed, done)))
                }
            },
        )
        .boxed()
    }

    /// The conversation's rows, records and settings, now and whenever one
    /// changes.
    pub(crate) fn watch(&self, to: &Conversation) -> BoxStream<'static, Watched> {
        let (held, read) = self.lane(to, |lane| (lane.held.subscribe(), lane.read.clone()));
        read.notify_one();
        futures::stream::unfold((held, true), |(mut held, first)| async move {
            if !first {
                held.changed().await.ok()?;
            }
            let now = held.borrow_and_update().watched();
            Some((now, (held, false)))
        })
        .boxed()
    }
}

/// Sends one conversation's rows, oldest first, one at a time.
struct Worker {
    to: Conversation,
    server: Arc<dyn Server>,
    disk: Disk,
    timing: Timing,
    held: Arc<watch::Sender<Held>>,
    read: Arc<Notify>,
    aheads: Aheads,
    /// The row being worked on and how often it went unanswered in a row.
    current: String,
    retries: u32,
}
impl Worker {
    async fn run(mut self) {
        let mut changes = self.held.subscribe();
        loop {
            let next = changes
                .borrow_and_update()
                .rows
                .iter()
                .find(|saved| saved.row.state == RowState::Sending)
                .cloned();
            match next {
                Some(saved) => self.step(saved).await,
                None => {
                    if changes.changed().await.is_err() {
                        return;
                    }
                }
            }
        }
    }

    /// One step for the oldest row that is being sent.
    async fn step(&mut self, saved: Saved) {
        let id = saved.id().to_owned();
        if self.current != id {
            self.current = id.clone();
            self.retries = 0;
        }
        // Taken back before anything left this device: that is all.
        if saved.row.cancelling && !saved.attempted {
            return self.settle(&id, RowState::Cancelled);
        }
        // Another account or organization is open: nobody can be asked.
        // The row says so, and goes on the moment its own is back.
        let waiting = (!self.server.open(&self.to))
            .then(|| zuse_protocol::methods::outbox::ANOTHER_ACCOUNT_OPEN.to_owned());
        if saved.row.waiting_for != waiting {
            self.held.send_modify(|held| {
                if let Some(saved) = held.rows.iter_mut().find(|saved| saved.id() == id) {
                    saved.row.waiting_for = waiting.clone();
                }
            });
        }
        if waiting.is_some() {
            let mut woke = zuse_sync::wake::subscribe();
            tokio::select! {
                () = tokio::time::sleep(self.timing.offline) => {}
                Ok(()) = woke.recv() => {}
                () = self.interrupted(&id), if !saved.row.cancelling => {}
            }
            return;
        }
        if saved.row.cancelling {
            return self.cancel(&saved).await;
        }
        if saved.placed.len() < saved.row.files.len() {
            return self.upload(&saved).await;
        }
        let Some(body) = &saved.body else {
            return self.freeze(&saved);
        };
        if !saved.attempted {
            // Saved first: from here on only the server knows.
            self.change(&id, |saved| saved.attempted = true);
        }
        let attempt = tokio::time::timeout(self.timing.attempt, self.server.submit(&self.to, body));
        let answer = tokio::select! {
            biased;
            () = self.interrupted(&id) => return,
            answer = attempt => answer.unwrap_or(Answer::None),
        };
        match answer {
            Answer::Receipt(receipt) if receipt.state == MessageState::Cancelled => {
                self.settle(&id, RowState::Cancelled);
            }
            Answer::Receipt(_) => self.taken(&id),
            Answer::Refused(refusal) => {
                tracing::warn!(message = %id, code = %refusal.code, "a message was refused");
                self.settle(&id, RowState::Refused { refusal });
            }
            Answer::None => self.wait(&id).await,
        }
    }

    /// The person cancelled one that may have left this device: the server
    /// says whether it runs.
    async fn cancel(&mut self, saved: &Saved) {
        let id = saved.id().to_owned();
        let body = serde_json::json!(Act {
            verb: Verb::Cancel,
            revision: None
        })
        .to_string();
        let attempt = self.server.act(&self.to, &id, &body);
        match tokio::time::timeout(self.timing.attempt, attempt)
            .await
            .unwrap_or(Answer::None)
        {
            Answer::Receipt(receipt) if receipt.state == MessageState::Cancelled => {
                self.settle(&id, RowState::Cancelled);
            }
            // A computer has it already: the record stands. A Stop is for
            // its turn then.
            Answer::Receipt(receipt) => {
                let over = matches!(
                    receipt.state,
                    MessageState::Finished | MessageState::Failed | MessageState::Interrupted
                );
                if !saved.discard && !over {
                    let stop = self.server.stop(&self.to, &id);
                    let stopped = tokio::time::timeout(self.timing.attempt, stop).await;
                    if !stopped.unwrap_or(false) {
                        return self.wait(&id).await;
                    }
                }
                self.taken(&id);
            }
            Answer::Refused(refusal) => self.settle(&id, RowState::Refused { refusal }),
            Answer::None => self.wait(&id).await,
        }
    }

    async fn upload(&mut self, saved: &Saved) {
        let (id, index) = (saved.id().to_owned(), saved.placed.len());
        let file = &saved.row.files[index];
        let before: u64 = saved.row.files[..index].iter().map(size).sum();
        // Started when it was attached: the same bytes under the same name.
        let ahead = file.upload_id.as_ref().and_then(|upload| {
            let aheads = aheads(&self.aheads);
            let ahead = aheads.get(upload).filter(|ahead| ahead.to == self.to)?;
            Some((ahead.placed.clone(), ahead.sent.clone()))
        });
        let mut placed = None;
        if let (Some((mut ahead, sent)), Some(upload)) = (ahead, &file.upload_id) {
            let waited = self
                .progress(&id, before, &sent, async {
                    let done = ahead.wait_for(Option::is_some).await;
                    done.ok().and_then(|done| done.clone())
                })
                .await;
            let Some(ended) = waited else { return };
            aheads(&self.aheads).remove(upload);
            placed = ended.and_then(Result::ok).map(Ok);
        }
        let placed = match placed {
            Some(placed) => placed,
            None => {
                let name = match &file.upload_id {
                    Some(upload) => upload.clone(),
                    None => digest(&format!("{id}:{index}")),
                };
                let sent = AtomicU64::new(0);
                let upload = self.server.upload(&self.to, &id, &name, file, &sent);
                match self.progress(&id, before, &sent, upload).await {
                    Some(placed) => placed,
                    None => return,
                }
            }
        };
        match placed {
            Ok(placed) => {
                self.retries = 0;
                let up = before + size(file);
                self.change(&id, |saved| {
                    if saved.placed.len() == index {
                        saved.placed.push(placed);
                        saved.row.uploaded = up;
                    }
                });
            }
            Err(UploadFailed::Refused(code)) => {
                let refusal = Refusal {
                    reason: RefusalReason::FileMissing,
                    code: code.to_owned(),
                    reference: None,
                    missing: vec![],
                };
                self.settle(&id, RowState::Refused { refusal });
            }
            Err(UploadFailed::NoAnswer(error)) => {
                tracing::info!(message = %id, %error, "a message's file is not uploaded yet");
                self.wait(&id).await;
            }
        }
    }

    /// Every file is placed: the request is what it is from now on.
    fn freeze(&self, saved: &Saved) {
        let mut submit = saved.row.submit.clone();
        for placed in &saved.placed {
            match placed {
                Placed::Held(asset) => submit.content.attachments.push(asset.clone()),
                Placed::Path(path) => submit.content.computer_files.push(path.clone()),
            }
        }
        let body = serde_json::json!(submit).to_string();
        self.change(saved.id(), |saved| {
            saved.body.get_or_insert(body);
        });
    }

    /// Run `work` on a file of row `id`, telling its watchers how far it is:
    /// `before` bytes of earlier files and `sent` of this one. `None`: the
    /// row went or was cancelled meanwhile.
    async fn progress<T>(
        &self,
        id: &str,
        before: u64,
        sent: &AtomicU64,
        work: impl Future<Output = T>,
    ) -> Option<T> {
        tokio::pin!(work);
        let interrupted = self.interrupted(id);
        tokio::pin!(interrupted);
        loop {
            tokio::select! {
                biased;
                () = &mut interrupted => return None,
                done = &mut work => return Some(done),
                () = tokio::time::sleep(PROGRESS_EVERY) => {
                    let up = before + sent.load(Ordering::Relaxed);
                    // Not saved: after a restart the file is counted again.
                    self.held.send_if_modified(|held| {
                        let row = held.rows.iter_mut().find(|saved| saved.id() == id);
                        match row {
                            Some(saved) if saved.row.uploaded < up => {
                                saved.row.uploaded = up.min(saved.row.upload_total);
                                true
                            }
                            _ => false,
                        }
                    });
                }
            }
        }
    }

    /// Returns once row `id` is gone or the person cancelled it.
    async fn interrupted(&self, id: &str) {
        let mut changes = self.held.subscribe();
        loop {
            let goes_on = changes
                .borrow_and_update()
                .rows
                .iter()
                .any(|saved| saved.id() == id && !saved.row.cancelling);
            if !goes_on || changes.changed().await.is_err() {
                return;
            }
        }
    }
    /// The wait before the next attempt. A connection that comes back ends
    /// it early, and so does the person taking the message back.
    async fn wait(&mut self, id: &str) {
        self.retries += 1;
        let offline = zuse_sync::wake::path_is_offline();
        let wait = if offline {
            self.timing.offline
        } else {
            self.timing.wait(self.retries)
        };
        let mut online = zuse_sync::wake::subscribe_online();
        let mut woke = zuse_sync::wake::subscribe();
        tracing::info!(message = %id, retries = self.retries, offline, "a message has no answer yet; it is sent again");
        let taken_back = |it: &Saved| it.id() == id && it.row.cancelling;
        let cancelling = self.held.borrow().rows.iter().any(taken_back);
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            () = self.interrupted(id), if !cancelling => {}
            Ok(()) = online.recv() => self.retries = 0,
            Ok(()) = woke.recv() => self.retries = 0,
        }
    }

    /// Change row `id`, on disk and for its watchers.
    fn change(&self, id: &str, change: impl FnOnce(&mut Saved)) {
        self.held.send_if_modified(|held| {
            let Some(saved) = held.rows.iter_mut().find(|saved| saved.id() == id) else {
                return false;
            };
            change(saved);
            if let Err(error) = self.disk.save(saved) {
                // Worked out again after a restart, under the same id.
                tracing::error!(message = %id, %error, "an outbox row could not be saved");
            }
            true
        });
    }
    fn settle(&self, id: &str, state: RowState) {
        let discarded = |saved: &Saved| saved.id() == id && saved.discard;
        if state == RowState::Cancelled && self.held.borrow().rows.iter().any(discarded) {
            // Removed by the person: nothing of it is kept, here or there.
            self.disk.remove(id);
            self.held.send_modify(|held| {
                held.rows.retain(|saved| saved.id() != id);
            });
            return;
        }
        self.change(id, |saved| {
            saved.row.state = state;
            saved.row.cancelling = false;
        });
    }
    /// The server has it: its record is the message from here on.
    fn taken(&self, id: &str) {
        self.disk.remove(id);
        self.held.send_modify(|held| {
            held.rows.retain(|saved| saved.id() != id);
        });
        self.read.notify_one();
    }
}

/// Keeps one conversation's records and settings current while somebody
/// watches.
struct Reader {
    to: Conversation,
    server: Arc<dyn Server>,
    timing: Timing,
    held: Arc<watch::Sender<Held>>,
    read: Arc<Notify>,
}
impl Reader {
    /// The worker listens too; anyone else is a watcher.
    fn watched(&self) -> bool {
        self.held.receiver_count() > 1
    }
    async fn run(self) {
        let mut changes = self.server.changes(&self.to);
        loop {
            tokio::select! {
                () = self.read.notified() => {}
                Some(()) = changes.next() => {}
            }
            let mut retries = 0;
            while self.watched() {
                let query = ReadQuery {
                    since: self.held.borrow().revision,
                    ..ReadQuery::default()
                };
                let read = self.server.read(&self.to, &query);
                match tokio::time::timeout(self.timing.attempt, read).await {
                    Ok(Some(Ok(read))) => {
                        let more = read.more;
                        self.held.send_modify(|held| held.take(read));
                        if !more {
                            break;
                        }
                    }
                    // Final. The next change of the computer, message sent
                    // or window opened on the chat asks once more.
                    Ok(Some(Err(refusal))) => {
                        self.held.send_modify(|held| held.refusal = Some(refusal));
                        break;
                    }
                    _ => {
                        retries += 1;
                        tokio::time::sleep(self.timing.wait(retries)).await;
                    }
                }
            }
        }
    }
}
