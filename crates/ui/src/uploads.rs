//! Files on their way to a computer: the one uploader.
//!
//! ```text
//! attached file (its bytes stay with the draft)
//!   ─▶ staged: chunks, in the engine that takes them
//!        ─▶ committed: a path on a computer, or a stored file
//!   staging missing or expired ─▶ staged again from the attached file
//! ```
//!
//! Every surface uploads through [`upload_files`] (or [`upload_attachment`],
//! one file through an engine), whichever computer the file is for; a
//! [`Policy`] says how a route moves bytes. Callers say who the files are
//! for, not how they get there: [`to_cloud`] picks the route to a cloud
//! computer, and [`for_chat`] does for whatever runs a chat. Why a file couldn't go is always
//! an [`UploadError`], decided in one place ([`UploadError::from_reply`]).
use crate::attachments::StagedAttachment;
use crate::state::{CloudTarget, EngineHandle};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use futures::FutureExt as _;
use futures::future::LocalBoxFuture;
use gpui::BackgroundExecutor;
use serde_json::{Value, json};
use sha2::Digest as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;
use zuse_protocol::cloud_assets::{CHUNK_BYTES, committed_name, staging_missing};
use zuse_rpc::{RpcError, methods};

/// Why a file didn't upload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UploadError {
    /// The connection to the computer is down.
    Offline,
    /// The cloud service or its storage didn't answer.
    Unreachable,
    /// A request, or the whole upload, ran out of time.
    TimedOut,
    /// The engine no longer holds the file's chunks (it restarted, or they
    /// expired). Uploads recover from this by themselves; it is only seen
    /// when the chunks go missing twice.
    StagingExpired,
    /// Nobody needs the upload any more.
    Stopped,
    /// The computer or the service refused the file, in its own words.
    Refused(String),
}

impl UploadError {
    /// Read a failed call's text: the one place it becomes a reason. Errors
    /// cross connections as text, so released peers' answers read the same.
    fn from_reply(error: &str) -> Self {
        if error == "connection closed" || error.starts_with("transport: ") {
            Self::Offline
        } else if crate::state::connection_health::unreachable_error(error) {
            Self::Unreachable
        } else if staging_missing(error) {
            Self::StagingExpired
        } else {
            Self::Refused(error.to_owned())
        }
    }
}
impl From<RpcError> for UploadError {
    fn from(error: RpcError) -> Self {
        Self::from_reply(&error.to_string())
    }
}
impl From<String> for UploadError {
    fn from(error: String) -> Self {
        Self::from_reply(&error)
    }
}
impl From<&str> for UploadError {
    fn from(error: &str) -> Self {
        Self::from_reply(error)
    }
}
impl std::fmt::Display for UploadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Offline => "the connection dropped, the computer may be offline",
            Self::Unreachable => "Zuse cloud couldn't be reached",
            Self::TimedOut => "the upload took too long",
            Self::StagingExpired => "the computer lost the file while it uploaded",
            Self::Stopped => "the upload was stopped",
            Self::Refused(reason) => reason.trim_end_matches('.'),
        })
    }
}

/// How often the progress label repaints while bytes move.
pub(crate) const PAINT_INTERVAL: Duration = Duration::from_millis(250);

/// How a route moves bytes.
pub(crate) struct Policy {
    /// The file's bytes per chunk.
    chunk_bytes: usize,
    /// Whether chunks name the file's size, which storage links need.
    sized: bool,
    /// The name a commit gives the file.
    file_name: fn(&str) -> &str,
    /// Chunks in flight at once, across every file of the upload. Chunks are
    /// idempotent by sequence.
    in_flight: usize,
    /// Tries per chunk and per commit, and the wait after try `attempt` of
    /// chunk `seq`.
    chunk_attempts: u32,
    commit_attempts: u32,
    backoff: fn(attempt: u32, seq: usize) -> Duration,
    /// The first window of chunks, while the connection may still be coming
    /// up, and the later ones.
    first_timeout: Duration,
    chunk_timeout: Duration,
    commit_timeout: Duration,
    /// The whole upload, by its number of chunks.
    budget: fn(chunks: usize) -> Duration,
    /// What a commit's reply says the file became.
    receipt: fn(&StagedAttachment, &Value) -> Result<Value, UploadError>,
}

/// Straight to a computer, through its engine.
///
/// A chunk rides one relay frame, capped at 1 MiB: 510 000 bytes are 680 000
/// base64 characters, which leaves ~35% headroom, and each chunk but the last
/// encodes without padding, so the computer can join them. Three in flight
/// hide each chunk's round trip without flooding the relay socket.
pub(crate) static COMPUTER_ROUTE: Policy = Policy {
    chunk_bytes: 510_000,
    sized: false,
    file_name: |name| name,
    in_flight: 3,
    chunk_attempts: 3,
    commit_attempts: 1,
    // Staggered so chunks that failed together don't collide again.
    backoff: |attempt, seq| Duration::from_millis(50 * u64::from(attempt) * (seq as u64 + 1)),
    first_timeout: Duration::from_secs(90),
    chunk_timeout: Duration::from_secs(30),
    // Outlasts the engine's assembly on another computer.
    commit_timeout: Duration::from_secs(150),
    // A flapping link whose chunks keep landing on a later try must still
    // end, not read "Sending…" for hours.
    // Past 900 s a large file gets 2 s a chunk (about 250 KB/s).
    budget: |chunks| {
        let chunks = chunks as u64;
        Duration::from_secs((120 + 15 * chunks).min(900.max(2 * chunks)))
    },
    receipt: |_, reply| {
        reply["path"]
            .as_str()
            .map(|path| json!(path))
            .ok_or_else(|| "the computer didn't say where it put the file".into())
    },
};

/// To object storage, sealed and sent by this computer's engine.
///
/// Storage takes ~0.7 s to answer a write however small it is, so the upload
/// is as fast as the number of chunks overlapping that wait. 32 puts all of
/// eight 2 MB images in one wave; chunks are 512 KB, so at most ~16 MB of
/// encoded chunks are held here.
pub(crate) static STORAGE_ROUTE: Policy = Policy {
    chunk_bytes: CHUNK_BYTES,
    sized: true,
    file_name: committed_name,
    in_flight: 32,
    chunk_attempts: ATTEMPTS,
    commit_attempts: ATTEMPTS,
    backoff: |attempt, _| backoff(attempt),
    first_timeout: CHUNK_TIMEOUT,
    chunk_timeout: CHUNK_TIMEOUT,
    commit_timeout: Duration::from_secs(150),
    budget: |_| UPLOAD_BUDGET,
    // The stored file must be exactly the attached one.
    receipt: |file, reply| {
        let (asset, bytes) = (&reply["asset"], file.bytes());
        if asset["sizeBytes"] != bytes.len() || asset["sha256"] != digest(bytes) {
            return Err("the stored file doesn't match the attached one".into());
        }
        Ok(asset.clone())
    },
};

/// One stored chunk's request; a slow link still moves 512 KB well within this.
pub(crate) const CHUNK_TIMEOUT: Duration = Duration::from_secs(60);
/// Tries per storage request before the upload shows Retry and Remove.
pub(crate) const ATTEMPTS: u32 = 5;
/// The whole upload to storage, inside the server's hold on a first turn
/// (`PENDING_ASSET_WAIT_MS`, 15 minutes).
pub(crate) const UPLOAD_BUDGET: Duration = Duration::from_secs(12 * 60);

/// The wait before try `attempt + 1`: 1 s, 2 s, 4 s, 8 s, at most 16 s.
pub(crate) fn backoff(attempt: u32) -> Duration {
    Duration::from_secs((1u64 << attempt.saturating_sub(1).min(4)).min(16))
}

/// One upload call (`UploadChunk` or `UploadCommit`), to wherever a route
/// sends it.
pub(crate) type Call<'a> =
    dyn Fn(&'static str, Value) -> LocalBoxFuture<'a, Result<Value, UploadError>> + 'a;

/// Progress of a launch's uploads, shared with the status line.
#[derive(Clone, Default)]
pub(crate) struct Progress {
    sent: Arc<AtomicU64>,
    /// Requests waiting to be sent again.
    retrying: Arc<AtomicUsize>,
    /// Files already committed, with what the server recorded for each: a
    /// Retry skips them.
    committed: Arc<std::sync::Mutex<std::collections::HashMap<String, Value>>>,
    total: u64,
    name: String,
    files: usize,
    /// The file that ran out of attempts: Remove takes it out of the draft.
    pub(crate) failed: Option<String>,
    /// Set when nobody needs the upload any more (its chip left the draft):
    /// requests not yet sent aren't, and nothing commits.
    stopped: Arc<std::sync::atomic::AtomicBool>,
}

impl Progress {
    pub(crate) fn new(files: &[StagedAttachment]) -> Self {
        Self {
            total: files.iter().map(|file| file.bytes().len() as u64).sum(),
            name: files
                .first()
                .map(|file| file.name.clone())
                .unwrap_or_default(),
            files: files.len(),
            ..Default::default()
        }
    }
    /// Progress for a Retry: files `previous` committed count as sent and
    /// are not uploaded again.
    pub(crate) fn resume(files: &[StagedAttachment], previous: Option<&Progress>) -> Self {
        let progress = Self::new(files);
        if let Some(previous) = previous {
            let committed = previous.committed.lock().unwrap().clone();
            let sent: u64 = files
                .iter()
                .filter(|file| committed.contains_key(&file.id))
                .map(|file| file.bytes().len() as u64)
                .sum();
            progress.sent.store(sent, Ordering::Relaxed);
            *progress.committed.lock().unwrap() = committed;
        }
        progress
    }
    /// Progress for `files` that counts into `sent` (shared with a chip's
    /// ring) and stops when `stopped` is set.
    pub(crate) fn counting(
        files: &[StagedAttachment],
        sent: Arc<AtomicU64>,
        stopped: Arc<std::sync::atomic::AtomicBool>,
    ) -> Self {
        Self {
            sent,
            stopped,
            ..Self::new(files)
        }
    }
    /// Record `file` as already committed (uploaded as soon as it was
    /// attached): the upload skips it and counts its bytes as sent.
    pub(crate) fn mark_committed(&self, file: &StagedAttachment, asset: Value) {
        let mut committed = self.committed.lock().unwrap();
        if committed.insert(file.id.clone(), asset).is_none() {
            self.sent
                .fetch_add(file.bytes().len() as u64, Ordering::Relaxed);
        }
    }
    /// Stop the upload: requests already sent finish, nothing more is sent
    /// and nothing commits.
    pub(crate) fn stop(&self) {
        self.stopped.store(true, Ordering::Relaxed);
    }
    pub(crate) fn stopped(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
    }
    /// The sent-bytes counter, for an upload that counts its own bytes.
    pub(crate) fn counter(&self) -> Arc<AtomicU64> {
        self.sent.clone()
    }
    pub(crate) fn set_sent(&self, sent: u64) {
        self.sent.store(sent, Ordering::Relaxed);
    }
    pub(crate) fn sent(&self) -> u64 {
        self.sent.load(Ordering::Relaxed).min(self.total)
    }
    pub(crate) fn percent(&self) -> u64 {
        (self.sent() * 100).checked_div(self.total).unwrap_or(0)
    }
    /// "Uploading shot.png · 42%", or "Retrying upload · 42%" while a slow or
    /// dropped request is being sent again.
    pub(crate) fn label(&self) -> String {
        let percent = self.percent();
        if self.retrying.load(Ordering::Relaxed) > 0 {
            return format!("Retrying upload · {percent}%");
        }
        if self.files == 1 {
            format!("Uploading {} · {percent}%", self.name)
        } else {
            format!("Uploading {} files · {percent}%", self.files)
        }
    }
    /// What the server recorded for each of `files` that has committed, in
    /// their order.
    pub(crate) fn assets(&self, files: &[StagedAttachment]) -> Vec<Value> {
        let committed = self.committed.lock().unwrap();
        files
            .iter()
            .filter_map(|file| committed.get(&file.id).cloned())
            .collect()
    }
    /// The status line's detail: bytes sent of the total.
    pub(crate) fn detail(&self) -> String {
        format!("{} of {}", megabytes(self.sent()), megabytes(self.total))
    }
}

fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1_000_000.0)
}

pub(crate) fn digest(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(bytes))
}

/// Why the uploads stopped: the file and its reason.
#[derive(Debug)]
pub(crate) struct Failure {
    pub file: String,
    pub name: String,
    pub error: UploadError,
}
impl Failure {
    fn of(file: &StagedAttachment, error: UploadError) -> Self {
        Self {
            file: file.id.clone(),
            name: file.name.clone(),
            error,
        }
    }
}
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} couldn't be uploaded: {}", self.name, self.error)
    }
}

/// Upload every file; `progress` counts the bytes that landed and keeps what
/// each file became ([`Progress::assets`]). Files it already has are skipped.
pub(crate) async fn upload_files(
    call: &Call<'_>,
    executor: &BackgroundExecutor,
    policy: &Policy,
    files: &[StagedAttachment],
    progress: &Progress,
) -> Result<(), Failure> {
    use futures::{StreamExt as _, TryStreamExt as _};
    let transfer = Transfer {
        call,
        executor,
        policy,
        progress,
    };
    let pending: Vec<&StagedAttachment> = {
        let committed = progress.committed.lock().unwrap();
        files
            .iter()
            .filter(|file| !committed.contains_key(&file.id))
            .collect()
    };
    // Every chunk of every file shares one window, in file order; a file
    // commits the moment its last chunk lands, while the others still go.
    let remaining: Vec<std::cell::Cell<usize>> = pending
        .iter()
        .map(|file| std::cell::Cell::new(policy.chunks(file)))
        .collect();
    let (remaining, transfer) = (&remaining, &transfer);
    let total = remaining.iter().map(std::cell::Cell::get).sum();
    let chunks = pending
        .iter()
        .enumerate()
        .flat_map(|(index, file)| (0..policy.chunks(file)).map(move |seq| (index, *file, seq)));
    let upload = futures::stream::iter(chunks)
        .map(|(index, file, seq)| async move {
            if progress.stopped() {
                return Err(Failure::of(file, UploadError::Stopped));
            }
            let failed = |error| Failure::of(file, error);
            transfer.chunk(file, seq).await.map_err(failed)?;
            let left = remaining[index].get() - 1;
            remaining[index].set(left);
            if left == 0 && !progress.stopped() {
                let stored = match transfer.commit(file).await {
                    // The engine no longer holds the chunks; the file is
                    // still here, so it goes up once more.
                    Err(UploadError::StagingExpired) => transfer.again(file).await,
                    result => result,
                }
                .map_err(failed)?;
                progress
                    .committed
                    .lock()
                    .unwrap()
                    .insert(file.id.clone(), stored);
            }
            Ok::<_, Failure>(())
        })
        .buffer_unordered(policy.in_flight)
        .try_collect::<Vec<()>>();
    futures::pin_mut!(upload);
    match futures::future::select(upload, executor.timer((policy.budget)(total))).await {
        futures::future::Either::Left((result, _)) => result.map(|_| ()),
        futures::future::Either::Right(_) => {
            // The first file still not there is the one to name.
            let committed = progress.committed.lock().unwrap();
            pending
                .iter()
                .find(|file| !committed.contains_key(&file.id))
                .map_or(Ok(()), |file| Err(Failure::of(file, UploadError::TimedOut)))
        }
    }
}

impl Policy {
    /// An empty file still sends one empty chunk: a commit needs it staged.
    fn chunks(&self, file: &StagedAttachment) -> usize {
        file.bytes().len().div_ceil(self.chunk_bytes).max(1)
    }
}

/// Marks one request as waiting to be sent again until it settles (or is
/// dropped), so the label says "Retrying" while any request is.
struct Retrying<'a>(&'a AtomicUsize);
impl<'a> Retrying<'a> {
    fn start(count: &'a AtomicUsize) -> Self {
        count.fetch_add(1, Ordering::Relaxed);
        Self(count)
    }
}
impl Drop for Retrying<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// One upload's route and progress.
struct Transfer<'a, 'c> {
    call: &'a Call<'c>,
    executor: &'a BackgroundExecutor,
    policy: &'a Policy,
    progress: &'a Progress,
}
impl Transfer<'_, '_> {
    async fn chunk(&self, file: &StagedAttachment, seq: usize) -> Result<(), UploadError> {
        let (policy, bytes) = (self.policy, file.bytes());
        let start = seq * policy.chunk_bytes;
        let chunk = &bytes[start..(start + policy.chunk_bytes).min(bytes.len())];
        let mut params = json!({
            "uploadId": file.id,
            "seq": seq,
            "data": STANDARD.encode(chunk),
        });
        if policy.sized {
            params["size"] = json!(bytes.len());
        }
        let timeout = if seq < policy.in_flight {
            policy.first_timeout
        } else {
            policy.chunk_timeout
        };
        self.send(
            methods::UPLOAD_CHUNK,
            params,
            seq,
            timeout,
            policy.chunk_attempts,
        )
        .await?;
        self.progress
            .sent
            .fetch_add(chunk.len() as u64, Ordering::Relaxed);
        Ok(())
    }
    async fn commit(&self, file: &StagedAttachment) -> Result<Value, UploadError> {
        let policy = self.policy;
        let params = json!({"uploadId": file.id, "fileName": (policy.file_name)(&file.name)});
        let reply = self
            .send(
                methods::UPLOAD_COMMIT,
                params,
                0,
                policy.commit_timeout,
                policy.commit_attempts,
            )
            .await?;
        (policy.receipt)(file, &reply)
    }
    /// Stage a file from the start and commit it.
    async fn again(&self, file: &StagedAttachment) -> Result<Value, UploadError> {
        tracing::warn!(name = %file.name, "upload staging was gone; uploading the file again");
        self.progress
            .sent
            .fetch_sub(file.bytes().len() as u64, Ordering::Relaxed);
        for seq in 0..self.policy.chunks(file) {
            self.chunk(file, seq).await?;
        }
        self.commit(file).await
    }
    /// One request with its timeout, sent again with backoff up to `attempts`.
    async fn send(
        &self,
        method: &'static str,
        params: Value,
        seq: usize,
        timeout: Duration,
        attempts: u32,
    ) -> Result<Value, UploadError> {
        let mut attempt = 1;
        let mut retrying = None;
        loop {
            let request = (self.call)(method, params.clone());
            let timer = self.executor.timer(timeout);
            let result = match futures::future::select(request, timer).await {
                futures::future::Either::Left((result, _)) => result,
                futures::future::Either::Right(_) => Err(UploadError::TimedOut),
            };
            match result {
                Ok(value) => return Ok(value),
                // Asking again can't bring the chunks back.
                Err(error @ UploadError::StagingExpired) => return Err(error),
                Err(error) if attempt < attempts && !self.progress.stopped() => {
                    tracing::warn!(%error, attempt, seq, method, "upload retry");
                    retrying.get_or_insert_with(|| Retrying::start(&self.progress.retrying));
                    self.executor
                        .timer((self.policy.backoff)(attempt, seq))
                        .await;
                    attempt += 1;
                }
                Err(error) => return Err(error),
            }
        }
    }
}

/// Whose uploads folder an engine puts a file in.
#[derive(Clone, Copy)]
pub(crate) enum Destination<'a> {
    /// The engine's own.
    Engine,
    /// Another device's, through the engine.
    Device(&'a str),
    /// The cloud computer the engine is connected to.
    Computer,
}
impl<'a> Destination<'a> {
    pub(crate) fn device(device: Option<&'a str>) -> Self {
        device.map_or(Self::Engine, Self::Device)
    }
}

/// Upload one file through `engine`, as `upload_id`; returns its path on the
/// destination. `sent` counts its bytes as they land.
pub(crate) async fn upload_attachment(
    engine: &EngineHandle,
    executor: &BackgroundExecutor,
    destination: Destination<'_>,
    upload_id: &str,
    attachment: &StagedAttachment,
    sent: Option<Arc<AtomicU64>>,
) -> Result<String, UploadError> {
    // A cloud chat's files go straight to its computer whichever device the
    // chat names: through the service they would pass its server.
    let destination = match destination {
        Destination::Device(_) if engine.cloud_target().is_some() => Destination::Computer,
        destination => destination,
    };
    let call = |method: &'static str, mut params: Value| {
        match destination {
            Destination::Engine => {}
            Destination::Device(device) => params["targetDeviceId"] = json!(device),
            Destination::Computer => params["computer"] = json!(true),
        }
        async move { Ok(engine.client().call(method, params).await?) }.boxed_local()
    };
    upload_one(&call, executor, upload_id, attachment, sent).await
}

/// [`upload_attachment`] with each call routed by `call`.
pub(crate) async fn upload_one(
    call: &Call<'_>,
    executor: &BackgroundExecutor,
    upload_id: &str,
    attachment: &StagedAttachment,
    sent: Option<Arc<AtomicU64>>,
) -> Result<String, UploadError> {
    let mut file = attachment.clone();
    file.id = upload_id.to_owned();
    let files = std::slice::from_ref(&file);
    let progress = Progress::counting(files, sent.unwrap_or_default(), Default::default());
    upload_files(call, executor, &COMPUTER_ROUTE, files, &progress)
        .await
        .map_err(|failure| failure.error)?;
    let path = progress.assets(files).pop();
    Ok(path
        .as_ref()
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned())
}

/// Files going straight to a connected computer that make no progress for
/// this long go to object storage instead.
pub(crate) const STALL: Duration = Duration::from_secs(30);

/// Files going straight to a connected computer at once. Each file waits a
/// round trip for its chunk and another for its commit, so screenshots
/// (one chunk each since they go as JPEGs) overlap those waits; with each
/// file's 3 chunks in flight this keeps at most 12 chunks (~8 MB) queued in
/// the connection's relay, whose shared buffer closes connections that
/// overfill it.
const COMPUTER_FILES_AT_ONCE: usize = 4;

/// The way files go to a cloud computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Route {
    /// Over its own connection.
    Computer,
    /// Into object storage, for it to fetch.
    Storage,
}

/// Where a cloud computer finds the files, in their order.
pub(crate) enum Placed {
    /// Paths on the computer.
    Computer(Vec<String>),
    /// What storage recorded for each.
    Stored(Vec<Value>),
}

/// Put `files` where cloud computer `target` can read them: straight to the
/// computer over `computer`, its live connection, else (or if that fails or
/// stalls) straight to object storage. No other way: a file's bytes never
/// pass through the API server. `start` gives each route its progress, or
/// `None` when nobody waits for the files any more.
pub(crate) async fn to_cloud(
    executor: &BackgroundExecutor,
    target: &CloudTarget,
    computer: Option<&EngineHandle>,
    files: &[StagedAttachment],
    mut start: impl FnMut(Route) -> Option<Progress>,
) -> Result<Placed, Failure> {
    let mut start = |route| {
        start(route).ok_or_else(|| Failure {
            file: String::new(),
            name: String::new(),
            error: UploadError::Stopped,
        })
    };
    if let Some(engine) = computer {
        let progress = start(Route::Computer)?;
        match to_computer(engine, executor, files, &progress).await {
            Ok(paths) => return Ok(Placed::Computer(paths)),
            Err(error) => {
                tracing::warn!(%error, "files go to object storage instead of their computer");
            }
        }
    }
    let progress = start(Route::Storage)?;
    let call = storage_call(target);
    upload_files(&call, executor, &STORAGE_ROUTE, files, &progress).await?;
    Ok(Placed::Stored(progress.assets(files)))
}

/// Upload straight to the connected cloud computer behind `engine`, ending
/// with an error when nothing moves for [`STALL`]. Returns their paths there,
/// in order. For files that are no use anywhere else (an edit to a message
/// queued on that computer); the rest go through [`to_cloud`].
pub(crate) async fn to_computer(
    engine: &EngineHandle,
    executor: &BackgroundExecutor,
    files: &[StagedAttachment],
    progress: &Progress,
) -> Result<Vec<String>, UploadError> {
    use futures::{StreamExt as _, TryStreamExt as _};
    let done = std::cell::Cell::new(0usize);
    let upload = futures::stream::iter(files.iter())
        .map(|file| {
            let (done, sent) = (&done, progress.counter());
            async move {
                let path = upload_attachment(
                    engine,
                    executor,
                    Destination::Computer,
                    &file.id,
                    file,
                    Some(sent),
                )
                .await;
                done.set(done.get() + 1);
                path
            }
        })
        .buffered(COMPUTER_FILES_AT_ONCE)
        .try_collect::<Vec<_>>();
    futures::pin_mut!(upload);
    let mut seen = (progress.sent(), done.get());
    let mut moved = executor.now();
    loop {
        match futures::future::select(upload.as_mut(), executor.timer(PAINT_INTERVAL)).await {
            futures::future::Either::Left((result, _)) => return result,
            futures::future::Either::Right(_) => {
                let now = (progress.sent(), done.get());
                if now != seen {
                    seen = now;
                    moved = executor.now();
                } else if executor.now().duration_since(moved) >= STALL {
                    return Err(UploadError::TimedOut);
                }
            }
        }
    }
}

/// Put `files` where the chat `engine` runs can read them, and return how its
/// messages name them. On a cloud computer's engine they take [`to_cloud`];
/// otherwise they go through the engine to `device`, its own by default.
/// `upload_ids` go with `files`; `sent` counts bytes as they land.
pub(crate) async fn for_chat(
    executor: &BackgroundExecutor,
    engine: &EngineHandle,
    device: Option<&str>,
    files: &[StagedAttachment],
    upload_ids: &[String],
    sent: Arc<AtomicU64>,
) -> Result<Vec<String>, String> {
    let Some(target) = engine.cloud_target() else {
        let mut paths = Vec::new();
        for (file, id) in files.iter().zip(upload_ids) {
            let to = Destination::device(device);
            let path = upload_attachment(engine, executor, to, id, file, Some(sent.clone()))
                .await
                .map_err(|error| Failure::of(file, error).to_string())?;
            paths.push(path);
        }
        return Ok(paths);
    };
    for_cloud(executor, &target, Some(engine), files, sent).await
}

/// [`for_chat`] on cloud computer `target`, whose engine is `computer` while
/// there is one.
pub(crate) async fn for_cloud(
    executor: &BackgroundExecutor,
    target: &CloudTarget,
    computer: Option<&EngineHandle>,
    files: &[StagedAttachment],
    sent: Arc<AtomicU64>,
) -> Result<Vec<String>, String> {
    let files = files.to_vec();
    let files = executor
        .spawn(async move { crate::attachments::shrink_for_cloud(files) })
        .await;
    let progress = Progress::counting(&files, sent, Default::default());
    let computer = computer.filter(|engine| !engine.connection_stopped());
    let placed = to_cloud(executor, target, computer, &files, |_| {
        progress.set_sent(0);
        Some(progress.clone())
    });
    match placed.await.map_err(|failure| failure.to_string())? {
        Placed::Computer(paths) => Ok(paths),
        Placed::Stored(assets) => assets
            .into_iter()
            .map(|asset| {
                serde_json::from_value(asset)
                    .map_err(anyhow::Error::from)
                    .and_then(|asset| zuse_engine::cloud::task_commands::asset_ref(&asset))
                    .map_err(|error| error.to_string())
            })
            .collect(),
    }
}

/// Delete an upload in `target`'s object storage that no message took.
pub(crate) async fn discard(target: &CloudTarget, upload: &str) -> Result<(), UploadError> {
    let call = storage_call(target);
    call(
        zuse_protocol::cloud_assets::DISCARD,
        json!({"uploadId": upload}),
    )
    .await
    .map(|_| ())
}

/// [`Call`] to `target`'s object storage. The engine seals the bytes and puts
/// them there itself (`directOnly`): a service that can't hand out links
/// refuses the file instead of receiving it.
fn storage_call<'a>(
    target: &'a CloudTarget,
) -> impl Fn(&'static str, Value) -> LocalBoxFuture<'a, Result<Value, UploadError>> + 'a {
    move |method, mut params| {
        if method == methods::UPLOAD_CHUNK {
            params["directOnly"] = json!(true);
        }
        async move {
            let reply = target
                .controller
                .client()
                .call_scoped(
                    methods::CLOUD_TASK_ASSET,
                    json!({"workspaceId":target.workspace,"expectedAccountId":target.subject,
                        "expectedOrganizationId":target.organization,"method":method,"params":params}),
                )
                .await?;
            Ok(reply["data"].clone())
        }
        .boxed_local()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Another device that restarts (forgetting what it staged) just before
    /// the first commit.
    #[derive(Default)]
    struct Device {
        parts: Mutex<std::collections::BTreeMap<u64, String>>,
        restarted: std::sync::atomic::AtomicBool,
        received: Mutex<Vec<u8>>,
    }
    #[async_trait::async_trait]
    impl zuse_rpc::RpcService for Device {
        async fn handle(
            &self,
            method: &str,
            params: Value,
        ) -> Result<zuse_rpc::RpcReply, RpcError> {
            assert_eq!(params["targetDeviceId"], "desk");
            let mut parts = self.parts.lock().unwrap();
            if method == methods::UPLOAD_CHUNK {
                let data = params["data"].as_str().unwrap().to_owned();
                // One relay frame is at most 1 MiB, envelope included.
                assert!(data.len() + 1_024 < 1_048_576);
                parts.insert(params["seq"].as_u64().unwrap(), data);
                return Ok(zuse_rpc::RpcReply::Value(json!({"ok":true})));
            }
            if !self.restarted.swap(true, Ordering::SeqCst) {
                parts.clear();
                return Err(RpcError::Failed("Unknown or expired upload".into()));
            }
            // As the device does: join the text, then decode it.
            let joined: String = parts.values().map(String::as_str).collect();
            *self.received.lock().unwrap() = STANDARD.decode(joined).unwrap();
            Ok(zuse_rpc::RpcReply::Value(json!({"path":"/up/notes.bin"})))
        }
    }

    #[tokio::test]
    async fn a_file_lost_by_a_restarted_device_is_uploaded_again_whole() {
        let device = Arc::new(Device::default());
        let engine = EngineHandle::from_test_client(zuse_rpc::memory_client(device.clone()));
        let bytes: Vec<u8> = (0..1_100_003u32).map(|n| n as u8).collect();
        let file = StagedAttachment::from_file("notes.bin", bytes.clone());
        let sent = Arc::new(AtomicU64::new(0));
        let path = upload_attachment(
            &engine,
            &gpui_platform::background_executor(),
            Destination::Device("desk"),
            "upload-a",
            &file,
            Some(sent.clone()),
        )
        .await;
        assert_eq!(path.as_deref(), Ok("/up/notes.bin"));
        assert!(*device.received.lock().unwrap() == bytes, "every byte once");
        assert_eq!(sent.load(Ordering::Relaxed), bytes.len() as u64);
    }

    /// 2026-12-22: every failure read "the device may be offline", a refusal
    /// from an online computer included.
    #[test]
    fn only_a_dropped_connection_says_the_computer_may_be_offline() {
        let says = |error: RpcError| UploadError::from(error);
        for down in [RpcError::Closed, RpcError::Transport("reset".into())] {
            assert!(says(down).to_string().contains("may be offline"));
        }
        let unreachable = zuse_protocol::cloud_task_commands::TASK_UNREACHABLE;
        for (error, refused) in [
            (RpcError::Capability(unreachable.into()), false),
            (RpcError::Failed("Upload too large".into()), true),
            (
                RpcError::Failed(
                    "Workspace changed. Reopen this workspace before continuing.".into(),
                ),
                true,
            ),
        ] {
            let error = says(error);
            assert_eq!(
                matches!(error, UploadError::Refused(_)),
                refused,
                "{error:?}"
            );
            assert!(!error.to_string().contains("offline"), "{error}");
        }
        assert_eq!(
            says(RpcError::Failed("Upload too large".into())).to_string(),
            "Upload too large"
        );
    }
}
